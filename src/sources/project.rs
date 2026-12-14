//! Read only allowlisted, bounded, regular manifests. No script bodies,
//! dependency versions, or environment values are forwarded to prediction.
use super::{Catalog, Kind, atom};
use std::{
    fs::{self, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

const NAMES: [&str; 6] = [
    "package.json",
    "Cargo.toml",
    "pyproject.toml",
    "requirements.txt",
    "Makefile",
    "go.mod",
];
const LIMIT: u64 = 256 * 1024;
type Stamp = Option<(u64, i64, i64, u64)>;
#[derive(Default)]
pub struct Projects {
    last: Option<(std::path::PathBuf, Vec<Stamp>, Catalog)>,
}

pub(super) fn read(path: &Path, limit: u64) -> Option<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    let mut text = String::new();
    file.take(limit + 1).read_to_string(&mut text).ok()?;
    (text.len() <= limit as usize).then_some(text)
}
impl Projects {
    pub fn load(&mut self, cwd: &Path) -> Catalog {
        let stamps = NAMES
            .iter()
            .map(|name| {
                let m = fs::symlink_metadata(cwd.join(name)).ok()?;
                if !m.is_file() || m.len() > LIMIT {
                    return None;
                }
                Some((m.ino(), m.mtime(), m.mtime_nsec(), m.len()))
            })
            .collect::<Vec<_>>();
        if let Some((dir, old, project)) = &self.last
            && cwd == dir
            && old == &stamps
        {
            return project.clone();
        }
        let mut result = Catalog::default();
        for (name, stamp) in NAMES.iter().zip(&stamps) {
            if stamp.is_some()
                && let Some(text) = read(&cwd.join(name), LIMIT)
            {
                result.manifest(name, &text);
            }
        }
        self.last = Some((cwd.to_owned(), stamps, result.clone()));
        result
    }
}

impl Catalog {
    pub fn manifest(&mut self, name: &str, text: &str) {
        if text.len() > LIMIT as usize {
            return;
        }
        if name == "package.json" {
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(text) {
                for (field, kind) in [
                    ("scripts", Kind::NpmScript),
                    ("dependencies", Kind::NpmDep),
                    ("devDependencies", Kind::NpmDep),
                    ("peerDependencies", Kind::NpmDep),
                ] {
                    if let Some(map) = json[field].as_object() {
                        for (key, value) in map.iter().take(256) {
                            if value.is_string() {
                                self.add(kind, key);
                            }
                        }
                    }
                }
            }
            return;
        }
        let mut section = "";
        let mut python_list = false;
        for raw in text.lines().take(4096) {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') {
                section = line;
                continue;
            }
            let key = line
                .split_once('=')
                .map(|(s, _)| s.trim().trim_matches(['\'', '"']));
            match name {
                "Cargo.toml" => {
                    if let Some(key) = key {
                        if matches!(
                            section,
                            "[dependencies]" | "[build-dependencies]" | "[dev-dependencies]"
                        ) {
                            self.add(Kind::Crate, key);
                        }
                        if section == "[features]" {
                            self.add(Kind::Feature, key);
                        }
                        if section == "[[bin]]"
                            && key == "name"
                            && let Some((_, name)) = line.split_once('=')
                        {
                            self.add(Kind::Binary, name.trim().trim_matches(['\'', '"']));
                        }
                    }
                }
                "Makefile" if !raw.starts_with(['\t', ' ']) => {
                    if let Some((lhs, rhs)) = line.split_once(':')
                        && !rhs.starts_with('=')
                        && !lhs.contains(['=', '$', '%'])
                    {
                        for goal in lhs.split_ascii_whitespace().filter(|s| atom(s)) {
                            self.add(Kind::Make, goal);
                        }
                    }
                }
                "pyproject.toml" => {
                    if let Some(key) = key {
                        match section {
                            "[project.scripts]" | "[tool.poetry.scripts]" => {
                                self.add(Kind::PyScript, key)
                            }
                            "[tool.poetry.dependencies]" => self.add(Kind::PyDep, key),
                            _ => (),
                        }
                    }
                    if section == "[project]" && (python_list || key == Some("dependencies")) {
                        let list = if python_list {
                            line
                        } else if let Some((_, rest)) = line.split_once('[') {
                            rest
                        } else {
                            continue;
                        };
                        python_list = !list.trim_end_matches(',').ends_with(']');
                        for pkg in list.split(',').map(str::trim) {
                            if pkg.starts_with(['\'', '"']) {
                                self.python_dep(pkg.trim_matches(['\'', '"', ']']));
                            }
                        }
                    }
                }
                "requirements.txt" => self.python_dep(line),
                "go.mod" => {
                    if let Some((pkg, version)) =
                        line.trim_start_matches("require ").split_once(' ')
                        && version.starts_with('v')
                    {
                        self.add(Kind::GoDep, pkg);
                    }
                }
                _ => (),
            }
        }
    }
    fn python_dep(&mut self, text: &str) {
        let word = text
            .split(['=', '>', '<', '~', '!', '[', ';', ' '])
            .next()
            .unwrap_or_default();
        if atom(word) {
            self.add(Kind::PyDep, word);
        }
    }
}
