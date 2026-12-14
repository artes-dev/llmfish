mod context;
mod model;
mod terminal;
mod worker;

use anyhow::{Result, ensure};
use signal_hook::{consts::signal::*, flag};
use std::os::unix::fs::PermissionsExt;
use std::{
    env,
    fs::File,
    io::{self, IsTerminal, Read, Write},
    os::fd::AsRawFd,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use worker::{Prediction, Prompt, Worker};

fn setting(key: &str, maximum: usize) -> usize {
    env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(maximum)
        .min(maximum)
}

fn screen_tail(screen: &vt100::Screen, lines: usize) -> String {
    if lines == 0 || screen.alternate_screen() {
        return String::new();
    }
    // Fish signals the prompt on a separate pipe. By the time we read that
    // event, the PTY may already contain the prompt. Reserve its row in both
    // cases so it cannot displace the last line of command output.
    let end = usize::from(screen.cursor_position().0);
    screen
        .rows(0, screen.size().1.get())
        .take(end)
        .skip(end.saturating_sub(lines))
        .collect::<Vec<_>>()
        .join("\n")
}

// Only draw over empty cells. A right prompt, pager, wrapped line or cursor
// movement must never cause a hidden continuation to be inserted.
fn fits(screen: &vt100::Screen, p: &Prediction) -> bool {
    let (row, col) = screen.cursor_position();
    if screen.alternate_screen()
        || screen.hide_cursor()
        || usize::from(col) + p.suffix.len() >= usize::from(screen.size().1.get())
    {
        return false;
    }
    let before = screen.contents_between(row, 0, row, col);
    before.trim_end().ends_with(p.line.trim_end())
        && (col..col + p.suffix.len() as u16).all(|i| {
            screen
                .cell(row, i)
                .is_some_and(|cell| cell.contents().trim().is_empty())
        })
}

#[derive(Default)]
struct Display {
    candidate: Option<Prediction>,
    drawn: usize,
    accepting: Option<Prediction>,
}

impl Display {
    fn clear(&mut self) -> Result<()> {
        terminal::erase(std::mem::take(&mut self.drawn))?;
        Ok(())
    }
    fn input(&mut self) -> Result<()> {
        // Fish identifies the key (including Kitty keyboard protocol and vi
        // mode). Retain only what was actually visible at that keystroke.
        self.accepting = if self.drawn > 0 {
            self.candidate.take()
        } else {
            None
        };
        self.candidate = None;
        self.clear()
    }
    fn draw(&mut self, screen: &vt100::Screen) -> Result<()> {
        if self.drawn == 0
            && let Some(p) = &self.candidate
            && fits(screen, p)
        {
            terminal::paint(&p.suffix)?;
            self.drawn = p.suffix.len();
        }
        Ok(())
    }
    fn event(
        &mut self,
        msg: &str,
        worker: &Worker,
        screen: &vt100::Screen,
        reply: &mut File,
    ) -> Result<()> {
        self.clear()?;
        self.candidate = None;
        worker.cancel();
        let previous = self.accepting.take();
        if let Some(body) = msg.strip_prefix('P') {
            let mut fields = body.lines();
            let status = fields.next().unwrap_or("0").to_owned();
            let cwd = fields.next().unwrap_or("").to_owned();
            let history = fields
                .take(setting("LLMFISH_HISTORY", 20))
                .map(str::to_owned)
                .collect();
            worker.warm(Prompt {
                cwd,
                status,
                history,
                screen: screen_tail(screen, setting("LLMFISH_SCREEN_LINES", 6)),
            });
        } else if let Some(line) = msg.strip_prefix('E') {
            if context::eligible(line) {
                // A matching edit just advances through already-generated text.
                // No model round trip or allocation of another queued job.
                if let Some(mut p) = previous
                    && let Some(typed) = line.strip_prefix(&p.line)
                    && !typed.is_empty()
                    && p.suffix.starts_with(typed)
                    && typed.len() < p.suffix.len()
                {
                    p.suffix.drain(..typed.len());
                    p.line.push_str(typed);
                    p.id = worker.id();
                    self.candidate = Some(p);
                } else {
                    worker.edit(line);
                }
            }
        } else if let Some(line) = msg.strip_prefix('A') {
            if let Some(p) = previous.filter(|p| p.line == line) {
                reply.write_all(p.suffix.as_bytes())?;
            }
            reply.write_all(&[0])?;
        }
        Ok(())
    }
}

fn relay(mut master: File, mut events: File, mut reply: File, path: PathBuf) -> Result<()> {
    let resized = Arc::new(AtomicBool::new(true));
    let stop = Arc::new(AtomicBool::new(false));
    flag::register(SIGWINCH, resized.clone())?;
    for sig in [SIGTERM, SIGHUP, SIGINT] {
        flag::register(sig, stop.clone())?;
    }
    let _guard = terminal::Raw::enter()?;
    let mut worker = Worker::start(path)?;
    let mut display = Display::default();
    let mut parser = vt100::Parser::default();
    let mut pending = Vec::new();
    let mut input = Vec::new();
    let mut buf = [0u8; 16384];
    let mut fds = [
        0,
        master.as_raw_fd(),
        events.as_raw_fd(),
        worker.wake.as_raw_fd(),
    ]
    .map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    while !stop.load(Ordering::Relaxed) {
        if resized.swap(false, Ordering::Relaxed) {
            display.input()?;
            worker.cancel();
            let ws = terminal::size()?;
            terminal::resize(master.as_raw_fd(), &ws)?;
            parser.set_size(ws.ws_row.try_into()?, ws.ws_col.try_into()?);
        }
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, 250) } < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e.into());
        }
        if fds[0].revents != 0 {
            let n = io::stdin().read(&mut buf)?;
            if n == 0 {
                break;
            }
            display.input()?;
            worker.cancel();
            input.extend_from_slice(&buf[..n]);
        }
        // Backpressure large pastes without blocking output or a Fish reply.
        if !input.is_empty() {
            match master.write(&input) {
                Ok(n) => {
                    input.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                Err(e) if e.raw_os_error() == Some(libc::EIO) => break,
                Err(e) => return Err(e.into()),
            }
            fds[0].fd = if input.is_empty() { 0 } else { -1 };
            fds[1].events = libc::POLLIN | if input.is_empty() { 0 } else { libc::POLLOUT };
        }
        if fds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            let n = match master.read(&mut buf) {
                Ok(0) => break,
                Err(e) if e.raw_os_error() == Some(libc::EIO) => break,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                other => other?,
            };
            display.clear()?;
            let mut out = io::stdout().lock();
            out.write_all(&buf[..n])?;
            out.flush()?;
            parser.process(&buf[..n]);
        }
        if fds[2].revents != 0 {
            let n = events.read(&mut buf)?;
            for &b in &buf[..n] {
                if b == 0 {
                    display.event(
                        &String::from_utf8_lossy(&pending),
                        &worker,
                        parser.screen(),
                        &mut reply,
                    )?;
                    pending.clear();
                } else if pending.len() < 16384 {
                    pending.push(b);
                }
            }
        }
        if fds[3].revents != 0 {
            if worker.wake.read(&mut buf)? == 0 {
                fds[3].fd = -1;
            }
            for p in worker.results.try_iter() {
                if p.id == worker.id() {
                    display.candidate = Some(p);
                }
            }
        }
        display.draw(parser.screen())?;
    }
    display.clear()
}

fn main() -> Result<()> {
    if let Some(arg) = env::args_os().nth(1) {
        match arg.to_str() {
            Some("--version" | "-V") => println!("llmfish {}", env!("CARGO_PKG_VERSION")),
            Some("--help" | "-h") => println!(
                "Usage: llmfish [--help | --version]\n\nStart a Fish session with local inline suggestions.\nRight or Ctrl+F accepts. Type exit to leave.\n\nLLMFISH_HISTORY=0 disables history context.\nLLMFISH_SCREEN_LINES=0 disables screen context."
            ),
            _ => anyhow::bail!("unknown argument. Run llmfish --help for usage"),
        }
        return Ok(());
    }
    let path = env::var_os("LLMFISH_MODEL")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".cache/terllm.gguf"));
    ensure!(
        path.is_file(),
        "run ./setup.sh first (model missing at {})",
        path.display()
    );
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "requires an interactive terminal"
    );
    ensure!(
        env::var_os("LLMFISH_ACTIVE").is_none(),
        "already inside llmfish"
    );
    let dir = tempfile::Builder::new()
        .prefix("llmfish-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let events = terminal::fifo(&dir.path().join("events"))?;
    let reply = terminal::fifo(&dir.path().join("reply"))?;
    let (pid, master) = terminal::spawn(dir.path(), &terminal::size()?)?;
    relay(master, events, reply, path)?;
    let code = terminal::wait(pid)?;
    drop(dir);
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_excludes_scrollback_and_ansi() {
        let mut term = vt100::Parser::default();
        term.process(b"one\r\ntwo\r\n\x1b[31mthree\x1b[0m\r\n");
        assert_eq!(screen_tail(term.screen(), 2), "two\nthree");
        assert_eq!(screen_tail(term.screen(), 0), "");
        term.process(b"\x1b[?1049hhidden");
        assert_eq!(screen_tail(term.screen(), 6), "");
    }

    #[test]
    fn prompt_timing_does_not_change_last_output_row() {
        let mut term = vt100::Parser::default();
        term.process(b"$ echo bagel.txt\r\nbagel.txt\r\n");
        assert_eq!(screen_tail(term.screen(), 1), "bagel.txt");
        term.process(b"\x1b[32mTEST> \x1b[0m");
        assert_eq!(screen_tail(term.screen(), 1), "bagel.txt");
    }

    #[test]
    fn no_ghost_on_wrong_line_or_over_right_prompt() {
        let mut term = vt100::Parser::default();
        let p = Prediction {
            id: 0,
            line: "git sta".into(),
            suffix: "tus".into(),
        };
        term.process(b"$ git st");
        assert!(!fits(term.screen(), &p));
        term.process(b"a");
        assert!(fits(term.screen(), &p));
        term.process(b"\x1b7 X\x1b8");
        assert!(!fits(term.screen(), &p));
    }
}
