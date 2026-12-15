//! Last-resort prefix search. Only this thread owns the index or reads
//! saved history. A slow first lookup cannot block the next prediction.
use crate::worker::{Prompt, Work};
use llmfish::{
    context::{eligible, safe_suffix},
    sources::command_ok,
};
use std::{
    env,
    io::{self, Read},
    os::fd::AsRawFd,
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub fn enabled() -> bool {
    env::var_os("LLMFISH_HISTORY").is_none_or(|v| v == "all")
}

// Compressed prefix tree. The newest command below each node supplies
// both its edge label and its answer, even for a very broad prefix.
// Entries are ASCII and at most 120 bytes, so byte offsets are sufficient.
#[derive(Default)]
struct Index {
    newest: Arc<str>,
    end: usize,
    exact: bool,
    children: Vec<Index>,
}

impl Index {
    fn add(&mut self, cmd: &str) {
        if command_ok(cmd) {
            self.insert(Arc::from(cmd));
        }
    }

    fn insert(&mut self, cmd: Arc<str>) {
        if self.end == cmd.len() {
            self.exact = true;
            self.newest = cmd;
            return;
        }
        let at = self.end;
        let Some(child) = self
            .children
            .iter_mut()
            .find(|c| c.newest.as_bytes()[at] == cmd.as_bytes()[at])
        else {
            self.children.push(Self {
                end: cmd.len(),
                newest: cmd,
                exact: true,
                children: vec![],
            });
            return;
        };
        let common = at
            + child.newest.as_bytes()[at..child.end]
                .iter()
                .zip(&cmd.as_bytes()[at..])
                .take_while(|(a, b)| a == b)
                .count();
        if common < child.end {
            let old = std::mem::replace(
                child,
                Self {
                    end: common,
                    ..Default::default()
                },
            );
            child.children.push(old);
        }
        child.newest = cmd.clone();
        child.insert(cmd);
    }

    // Some("") means this complete command is known. Do not extend it.
    fn find(&self, prefix: &str) -> Option<&str> {
        let mut node = self;
        while node.end < prefix.len() {
            let at = node.end;
            node = node
                .children
                .iter()
                .find(|c| c.newest.as_bytes()[at] == prefix.as_bytes()[at])?;
            let end = node.end.min(prefix.len());
            if node.newest.as_bytes()[at..end] != prefix.as_bytes()[at..end] {
                return None;
            }
        }
        if node.end == prefix.len() && node.exact {
            return Some("");
        }
        node.newest.get(prefix.len()..)
    }
}

enum Job {
    Prompt(Arc<Prompt>),
    Miss(u64, u64, String),
    Stop,
}

pub struct Search {
    tx: mpsc::Sender<Job>,
    epoch: Arc<AtomicU64>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Search {
    pub fn start(publish: mpsc::Sender<Work>, current: Arc<AtomicU64>) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let epoch = Arc::new(AtomicU64::new(0));
        let active = epoch.clone();
        let handle = thread::Builder::new()
            .name("llmfish-history".into())
            .spawn(move || {
                let mut session = Index::default();
                let mut store = String::new();
                let mut saved = Index::default();
                let mut version = 0;
                while let Ok(job) = rx.recv() {
                    match job {
                        Job::Stop => break,
                        Job::Prompt(p) => {
                            if let Some(seed) = &p.seed {
                                version += 1;
                                session = Index::default();
                                saved = Index::default();
                                store.clone_from(&seed.store);
                                for s in seed.older.iter().rev() {
                                    session.add(s);
                                }
                            }
                            for s in p.history.iter().rev() {
                                session.add(s);
                            }
                        }
                        Job::Miss(prompt, id, line) => {
                            let stale = || current.load(Ordering::Relaxed) != id;
                            let changed = || active.load(Ordering::Acquire) != version;
                            if changed() || stale() {
                                continue;
                            }
                            let hit = session.find(&line).or_else(|| {
                                // A cold import can outlive this edit. Reuse it for
                                // the next miss, but never across a history reset.
                                if !store.is_empty() {
                                    // Fish can emit several edits for one burst of
                                    // input. Don't start an import for a transient
                                    // miss. Cached lookups never take this delay.
                                    thread::sleep(Duration::from_millis(5));
                                    if stale() || changed() {
                                        return None;
                                    }
                                    saved = load(&store, changed).unwrap_or_default();
                                    store.clear();
                                }
                                saved.find(&line)
                            });
                            if let Some(suffix) = hit
                                && !changed()
                                && !stale()
                                && safe_suffix(&line, suffix)
                                && publish
                                    .send(Work::History(prompt, id, suffix.to_owned()))
                                    .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            })?;
        Ok(Self {
            tx,
            epoch,
            handle: Some(handle),
        })
    }

    pub fn refresh(&self, p: Arc<Prompt>) {
        if p.seed.is_some() {
            self.epoch.fetch_add(1, Ordering::AcqRel);
        }
        let _ = self.tx.send(Job::Prompt(p));
    }

    pub fn miss(&self, prompt: u64, id: u64, line: &str) {
        if eligible(line) && line.is_ascii() && line.len() < 120 {
            let _ = self.tx.send(Job::Miss(prompt, id, line.to_owned()));
        }
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
        let _ = self.tx.send(Job::Stop);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

// Ask Fish itself to parse and deduplicate the named store. Never pass a
// command line to a new shell, source user configuration, or write history.
fn load(store: &str, changed: impl Fn() -> bool) -> Option<Index> {
    let (name, dir) = store.split_once('\n')?;
    let dir = Path::new(dir);
    if name.is_empty()
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || !dir.is_absolute()
        || !dir.ends_with("fish")
        || !dir
            .join(format!("{name}_history"))
            .symlink_metadata()
            .ok()?
            .is_file()
    {
        return None;
    }
    let mut child = Command::new(env::var_os("LLMFISH_FISH").unwrap_or_else(|| "fish".into()))
        .env_clear()
        .env("HOME", env::var_os("HOME")?)
        .env("XDG_DATA_HOME", dir.parent()?)
        .env("fish_history", name)
        .args([
            "--no-config",
            "-c",
            "builtin history search --null --reverse",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut pipe = child.stdout.take().unwrap();
    let mut index = Index::default();
    let mut buf = [0u8; 16384];
    let mut record = Vec::with_capacity(121);
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut fd = libc::pollfd {
        fd: pipe.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    while !changed() && Instant::now() < deadline {
        // A blocked history file must not strand shell shutdown or a reset.
        match unsafe { libc::poll(&mut fd, 1, 20) } {
            0 => continue,
            -1 => break,
            _ => (),
        }
        match pipe.read(&mut buf) {
            Ok(0) => {
                if let Ok(Some(status)) = child.try_wait() {
                    return status.success().then_some(index);
                }
                thread::sleep(Duration::from_millis(1));
            }
            Ok(n) => {
                for &byte in &buf[..n] {
                    if byte == 0 {
                        if let Ok(s) = std::str::from_utf8(&record) {
                            index.add(s);
                        }
                        record.clear();
                    } else if record.len() < 121 {
                        record.push(byte);
                    }
                }
            }
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_edges_match_a_newest_first_scan() {
        let mut tree = Index::default();
        let mut commands = Vec::new();
        for i in 0..2000 {
            let cmd = format!("tool build-{}", i * 137 % 983);
            tree.add(&cmd);
            commands.push(cmd);
        }
        for cmd in [
            "tool build",
            "tool batch",
            "tool build-192",
            "tool build-192-a",
        ] {
            tree.add(cmd);
            commands.push(cmd.to_owned());
        }
        for cmd in commands.iter().step_by(13) {
            for n in 2..=cmd.len() {
                let prefix = &cmd[..n];
                let want = if commands.iter().any(|c| c == prefix) {
                    Some("")
                } else {
                    commands.iter().rev().find_map(|c| c.strip_prefix(prefix))
                };
                assert_eq!(tree.find(prefix), want, "{prefix}");
            }
        }
        assert_eq!(tree.find("tool build-192"), Some(""));
        assert_eq!(tree.find("tool build-19"), Some(""));
        assert_eq!(tree.find("tool build-192-"), Some("a"));
        assert_eq!(tree.find("tool build-3x"), None);
        assert_eq!(tree.find("tool build-192-longer"), None);
    }

    #[test]
    fn private_and_unsafe_commands_never_enter_the_index() {
        let mut tree = Index::default();
        for s in [
            " echo hidden",
            "tool --token xyz",
            "tool \nsecond",
            "tool ab;date",
            "rm docs",
            "tool .env",
            "export X=y",
            "tool $HOME",
        ] {
            tree.add(s);
        }
        tree.add(&"a".repeat(121));
        assert!(tree.children.is_empty());
        assert!(load("../invalid\n/tmp/fish", || false).is_none());
        assert!(load("\n/tmp/fish", || false).is_none());
    }
}
