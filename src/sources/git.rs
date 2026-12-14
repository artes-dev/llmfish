//! Use read-only Git plumbing, never run hooks or working-tree clean filters.
use super::{Catalog, Kind, files::beneath};
use std::{
    fs::File,
    io::{self, Read},
    os::unix::{fs::MetadataExt, io::AsRawFd},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn query(cwd: &Path, args: &[&str], stale: &impl Fn() -> bool) -> Option<Vec<u8>> {
    if stale() {
        return None;
    }
    let mut child = Command::new("/usr/bin/git")
        .current_dir(cwd)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .args([
            "--no-pager",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut pipe = child.stdout.take().unwrap();
    let deadline = Instant::now() + Duration::from_millis(80);
    let mut bytes = vec![];
    let mut buf = [0; 8192];
    let ok = unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } >= 0;
    while ok && !stale() && Instant::now() < deadline && bytes.len() < 512 * 1024 {
        match pipe.read(&mut buf) {
            Ok(0) => {
                if let Ok(Some(status)) = child.try_wait() {
                    return status.success().then_some(bytes);
                }
            }
            Ok(n) => {
                bytes.extend_from_slice(&buf[..n]);
                continue;
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => (),
            Err(_) => break,
        }
        thread::sleep(Duration::from_millis(1));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

pub fn inspect(cwd: &Path, stale: &impl Fn() -> bool) -> Catalog {
    let mut out = Catalog::default();
    if !cwd.ancestors().take(12).any(|dir| {
        dir.join(".git")
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir() || m.is_file())
    }) {
        return out;
    }
    if let Some(data) = query(
        cwd,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--count=48",
            "--format=%(HEAD)%(refname:strip=2)",
            "refs/heads",
        ],
        stale,
    ) {
        for row in data.split(|&b| b == b'\n') {
            if let Some((&mark, name)) = row.split_first()
                && let Ok(name) = std::str::from_utf8(name)
            {
                out.add(
                    if mark == b'*' {
                        Kind::Current
                    } else {
                        Kind::Branch
                    },
                    name,
                );
            }
        }
    }
    // The current branch may be unborn or older than the 48 newest refs.
    if !out.0.contains_key(&Kind::Current)
        && let Some(data) = query(cwd, &["symbolic-ref", "--quiet", "--short", "HEAD"], stale)
        && let Ok(branch) = std::str::from_utf8(&data)
    {
        out.add(Kind::Current, branch.trim_end_matches('\n'));
    }
    // ls-files --debug reads the cached index only. Compare metadata as
    // a bounded, best-effort dirty hint instead of opening file contents.
    if let Ok(root) = File::open(cwd)
        && let Some(data) = query(cwd, &["ls-files", "--debug", "-z", "--", "."], stale)
    {
        let mut rest = data.as_slice();
        for _ in 0..512 {
            if stale() {
                break;
            }
            let Some(n) = rest.iter().position(|&b| b == 0) else {
                break;
            };
            let name = std::str::from_utf8(&rest[..n]);
            rest = &rest[n + 1..];
            let Some(end) = rest
                .iter()
                .enumerate()
                .filter(|(_, b)| **b == b'\n')
                .nth(4)
                .map(|(n, _)| n + 1)
            else {
                break;
            };
            let meta = std::str::from_utf8(&rest[..end]);
            rest = &rest[end..];
            if let (Ok(name), Ok(meta)) = (name, meta)
                && let Some(mtime) = meta
                    .lines()
                    .nth(1)
                    .and_then(|s| s.strip_prefix("  mtime: "))
                && let Some(file) = beneath(&root, name, false)
                && let Ok(m) = file.metadata()
                && m.is_file()
                && (mtime != format!("{}:{}", m.mtime(), m.mtime_nsec())
                    || !meta.contains(&format!("size: {}\t", m.len())))
            {
                out.add(Kind::Modified, name);
            }
        }
    }
    out
}
