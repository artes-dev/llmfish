//! Optional per-directory workflows. Only the collector reads or writes the profile.
use crate::context::{eligible, safe_suffix};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, DirBuilder, OpenOptions},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read, Seek, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

fn state() -> Option<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".local/state"))
        })?;
    Some(base.join("llmfish"))
}

pub fn forget() -> io::Result<()> {
    if let Some(dir) = state() {
        match fs::remove_file(dir.join("preferences")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            result => result?,
        }
    }
    Ok(())
}

fn key(value: &str) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

use crate::sources::command_ok as learnable;

#[derive(Clone, Default)]
pub struct Profile {
    dir: Option<PathBuf>,
    project: Option<u64>,
    previous: u64,
    penultimate: u64,
    // Frequency, weighted sequence matches and recency.
    choices: BTreeMap<String, (usize, usize, usize)>,
}

impl Profile {
    pub fn local() -> Self {
        let enabled = env::var("LLMFISH_PERSONALIZE").as_deref() == Ok("1")
            && env::var("LLMFISH_HISTORY")
                .ok()
                .and_then(|s| s.parse::<usize>().ok())
                != Some(0);
        Self {
            dir: if enabled { state() } else { None },
            ..Self::default()
        }
    }

    pub fn enabled(&self) -> bool {
        self.dir.is_some()
    }
    pub fn prepare(&mut self, cwd: &str, history: &[String]) {
        let previous = history.first();
        self.penultimate = history.get(1).map_or(0, |cmd| key(cmd));
        self.choices.clear();
        self.project = Path::new(cwd).is_absolute().then(|| key(cwd));
        self.previous = previous.map_or(0, |s| key(s));
    }
    #[cfg(test)]
    fn warm(&mut self, cwd: &str, prev: Option<&String>) {
        self.prepare(cwd, &prev.cloned().into_iter().collect::<Vec<_>>());
        self.read();
    }
    pub fn read(&mut self) {
        if let (Some(dir), Some(project)) = (&self.dir, self.project)
            && let Ok(rows) = update(dir, None)
        {
            self.rank(project, &rows);
        }
    }
    // Replay pre-recorded successes in memory. The same scoring code is
    // used for opted-in profiles, without touching a user state directory.
    pub fn simulated(cwd: &str, history: &[String], sequences: &[Vec<String>]) -> Self {
        let mut result = Self::default();
        result.prepare(cwd, history);
        let mut rows = String::new();
        for seq in sequences.iter().take(512) {
            if let [older, prev, cmd] = seq.as_slice()
                && learnable(cmd)
            {
                rows.push_str(&format!("1\t{}:{}\t{cmd}\n", key(prev), key(older)));
            }
        }
        result.rank(1, &rows);
        result
    }

    fn rank(&mut self, project: u64, rows: &str) {
        for (i, row) in rows.lines().enumerate() {
            let mut parts = row.splitn(3, '\t');
            if parts.next().and_then(|s| s.parse().ok()) != Some(project) {
                continue;
            }
            let mut keys = parts.next().unwrap_or("").split(':');
            let Some(prev) = keys.next().and_then(|s| s.parse::<u64>().ok()) else {
                continue;
            };
            let Some(cmd) = parts.next().filter(|s| learnable(s)) else {
                continue;
            };
            let item = self.choices.entry(cmd.to_owned()).or_default();
            item.0 += 1;
            if prev != 0 && prev == self.previous {
                // Older rows contain just the single predecessor.
                let both = self.penultimate != 0
                    && keys.next().and_then(|s| s.parse::<u64>().ok()) == Some(self.penultimate);
                item.1 += if both { 4 } else { 1 };
            }
            item.2 = i;
        }
    }

    pub fn learn(&self, command: &str) {
        if let (Some(dir), Some(project)) = (&self.dir, self.project)
            && learnable(command)
        {
            let row = format!(
                "{project}\t{}:{}\t{command}\n",
                self.previous, self.penultimate
            );
            // A read-only or unavailable state directory must not break completion.
            let _ = update(dir, Some(&row));
        }
    }

    pub fn predict(&self, line: &str) -> Option<String> {
        if !eligible(line) || self.choices.contains_key(line) {
            return None;
        }
        self.choices
            .range::<str, _>((std::ops::Bound::Included(line), std::ops::Bound::Unbounded))
            .take_while(|(cmd, _)| cmd.starts_with(line))
            .filter(|(cmd, (n, _, _))| {
                *n >= 2 && cmd.starts_with(line) && safe_suffix(line, &cmd[line.len()..])
            })
            .max_by_key(|(_, (n, pairs, recency))| (*n + 4 * *pairs, *recency))
            .map(|(cmd, _)| cmd[line.len()..].to_owned())
    }
}

// Serialize concurrent shells and cap storage at 512 observations across all projects.
fn update(dir: &Path, append: Option<&str>) -> io::Result<String> {
    if append.is_some() {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut file = OpenOptions::new()
        .read(true)
        .write(append.is_some())
        .create(append.is_some())
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("preferences"))?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
        || meta.nlink() != 1
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // Skip a busy snapshot. Give concurrent writers a short grace period,
    // but never hold up later prompts or session shutdown indefinitely.
    let mut retries = if append.is_some() { 10 } else { 0 };
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if retries > 0 => {
                retries -= 1;
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Err(e) => return Err(e.into()),
        }
    }
    let mut contents = String::new();
    Read::by_ref(&mut file)
        .take(96 * 1024)
        .read_to_string(&mut contents)?;
    if let Some(line) = append {
        contents.push_str(line);
        if let Some((i, _)) = contents.rmatch_indices('\n').nth(512) {
            contents.drain(..=i);
        }
        file.rewind()?;
        file.write_all(contents.as_bytes())?;
        file.set_len(contents.len() as u64)?;
    }
    Ok(contents)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preferences_survive_reopen_and_follow_context() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = || Profile {
            dir: Some(tmp.path().join("profile")),
            ..Profile::default()
        };
        let mut p = profile();
        for (prev, cmd, n) in [
            ("git diff", "cargo test --locked", 2),
            ("cargo fmt", "cargo test --release", 3),
        ] {
            p.warm("/work", Some(&prev.to_string()));
            for _ in 0..n {
                p.learn(cmd)
            }
        }
        let mut p = profile();
        p.warm("/work", Some(&"git diff".to_string()));
        assert_eq!(p.predict("cargo t").as_deref(), Some("est --locked"));
        p.warm("/work", None);
        assert_eq!(p.predict("cargo test --").as_deref(), Some("release"));
        p.warm("/other", None);
        assert!(p.predict("cargo").is_none());
    }

    #[test]
    fn storage_is_bounded_and_refuses_links() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("profile");
        for i in 0..520 {
            update(&dir, Some(&format!("1\t0\tcargo test {i}\n"))).unwrap();
        }
        let text = update(&dir, None).unwrap();
        assert_eq!(text.lines().count(), 512);
        assert_eq!(text.lines().next(), Some("1\t0\tcargo test 8"));
        let file = dir.join("preferences");
        let backup = dir.join("old");
        fs::rename(&file, &backup).unwrap();
        std::os::unix::fs::symlink(&backup, &file).unwrap();
        assert!(update(&dir, Some("1\t0\tbad\n")).is_err());
        assert_eq!(fs::read_to_string(backup).unwrap(), text);
    }

    #[test]
    fn excludes_private_and_unsafe_commands() {
        for cmd in [
            " echo hidden",
            "rm -rf data",
            "git --token value",
            "echo $HOME",
            "env A=B",
            "curl --header x",
            "cat .env",
            "foo; date",
            "sudo tee file",
            "git login foo",
        ] {
            assert!(!learnable(cmd), "{cmd}");
        }
    }
}
