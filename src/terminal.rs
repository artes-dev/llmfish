use anyhow::{Result, bail};
use std::{
    env,
    ffi::CString,
    fs::{File, OpenOptions},
    io::{self, Write},
    os::unix::{ffi::OsStrExt, io::FromRawFd},
    path::Path,
};

fn check(v: i32) -> io::Result<i32> {
    if v < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(v)
    }
}

pub fn size() -> Result<libc::winsize> {
    let mut ws = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    unsafe {
        check(libc::ioctl(0, libc::TIOCGWINSZ, &mut ws))?;
    }
    if ws.ws_row == 0 || ws.ws_col == 0 {
        ws.ws_row = 24;
        ws.ws_col = 80;
    }
    Ok(ws)
}

pub fn resize(fd: i32, ws: &libc::winsize) -> Result<()> {
    unsafe {
        check(libc::ioctl(fd, libc::TIOCSWINSZ, ws))?;
    }
    Ok(())
}

pub struct Raw(libc::termios);
impl Raw {
    pub fn enter() -> Result<Self> {
        unsafe {
            let mut saved = std::mem::zeroed();
            check(libc::tcgetattr(0, &mut saved))?;
            let mut attrs = saved;
            libc::cfmakeraw(&mut attrs);
            check(libc::tcsetattr(0, libc::TCSANOW, &attrs))?;
            Ok(Self(saved))
        }
    }
}
impl Drop for Raw {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(0, libc::TCSANOW, &self.0);
        }
    }
}

pub fn fifo(path: &Path) -> Result<File> {
    let name = CString::new(path.as_os_str().as_bytes())?;
    unsafe {
        check(libc::mkfifo(name.as_ptr(), 0o600))?;
    }
    Ok(OpenOptions::new().read(true).write(true).open(path)?)
}

// Fork before any worker threads exist. The slave inherits the original
// terminal's line settings. Only the parent subsequently switches to raw mode.
pub fn spawn(dir: &Path, ws: &libc::winsize, history_limit: usize) -> Result<(i32, File)> {
    let limit = CString::new(history_limit.to_string())?;
    let fish = CString::new(env::var("LLMFISH_FISH").unwrap_or_else(|_| "fish".into()))?;
    let dir = CString::new(dir.as_os_str().as_bytes())?;
    let script = CString::new(include_str!("../integration.fish"))?;
    let mut master = -1;
    unsafe {
        let pid = check(libc::forkpty(
            &mut master,
            std::ptr::null_mut(),
            std::ptr::null(),
            ws,
        ))?;
        if pid == 0 {
            libc::setenv(c"LLMFISH_CHANNEL".as_ptr(), dir.as_ptr(), 1);
            libc::setenv(c"LLMFISH_HISTORY_LIMIT".as_ptr(), limit.as_ptr(), 1);
            libc::setenv(c"LLMFISH_ACTIVE".as_ptr(), c"1".as_ptr(), 1);
            libc::execlp(
                fish.as_ptr(),
                fish.as_ptr(),
                c"-i".as_ptr(),
                c"-C".as_ptr(),
                script.as_ptr(),
                std::ptr::null::<libc::c_char>(),
            );
            libc::_exit(127);
        }
        let file = File::from_raw_fd(master);
        let flags = check(libc::fcntl(master, libc::F_GETFL))?;
        check(libc::fcntl(master, libc::F_SETFL, flags | libc::O_NONBLOCK))?;
        Ok((pid, file))
    }
}

pub fn wait(pid: i32) -> Result<i32> {
    let mut status = 0;
    if unsafe { libc::waitpid(pid, &mut status, 0) } < 0 {
        bail!("could not wait for Fish");
    }
    if libc::WIFEXITED(status) {
        Ok(libc::WEXITSTATUS(status))
    } else {
        Ok(128 + libc::WTERMSIG(status))
    }
}

pub fn paint(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    write!(out, "\x1b7\x1b[90m{text}\x1b8")?;
    out.flush()
}
pub fn erase(columns: usize) -> io::Result<()> {
    if columns > 0 {
        let mut out = io::stdout().lock();
        write!(out, "\x1b[{columns}X")?;
        out.flush()?;
    }
    Ok(())
}
