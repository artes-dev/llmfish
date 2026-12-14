//! Optional typed evidence for the compact model. Only the collectors perform I/O.
pub mod files;
pub mod git;
pub mod history;
pub mod project;

use crate::{
    Context,
    context::{clean, eligible, safe_suffix},
};
use history::History;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

pub fn command_ok(line: &str) -> bool {
    if !eligible(line)
        || !safe_suffix("", line)
        || line.len() > 120
        || !line
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b" .-_+/".contains(&c))
    {
        return false;
    }
    let lower = line.to_ascii_lowercase();
    ![
        "credential",
        "secret",
        "/.",
        "passwd",
        "auth",
        "login",
        "private",
        "access_key",
        "access-key",
        "cookie",
        "session",
        "keyring",
        ".env",
        ".ssh",
        "id_rsa",
        "--force",
    ]
    .iter()
    .any(|w| lower.contains(w))
        && !lower.split_ascii_whitespace().any(|w| {
            matches!(
                w,
                "sudo"
                    | "su"
                    | "rm"
                    | "rmdir"
                    | "dd"
                    | "push"
                    | "deploy"
                    | "publish"
                    | "reboot"
                    | "shutdown"
                    | "chmod"
                    | "chown"
                    | "shred"
                    | "kill"
                    | "env"
                    | "export"
                    | "set"
                    | "history"
                    | "passwd"
                    | "pass"
                    | "delete"
                    | "destroy"
                    | "purge"
                    | "reset"
                    | "--hard"
                    | "--password"
                    | "--key"
                    | "--header"
                    | "--token"
                    | "--"
                    | "-p"
            ) || w.split(['/', '.']).any(|s| s.len() > 24)
        })
}

fn atom(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 96
        && !s.starts_with(['.', '-'])
        && clean(s)
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
}

fn path_ok(s: &str) -> bool {
    s.len() <= 160 && clean(s) && s.split('/').all(atom)
}

fn path_position(before: &str) -> bool {
    matches!(
        before,
        "git add"
            | "git diff"
            | "git diff --"
            | "git add --"
            | "git log --"
            | "git status --"
            | "cd"
            | "pushd"
    ) || matches!(
        before.split(' ').next(),
        Some(
            "cat"
                | "bat"
                | "wc"
                | "head"
                | "tail"
                | "less"
                | "more"
                | "ls"
                | "file"
                | "stat"
                | "du"
                | "vim"
                | "nano"
                | "nvim"
                | "diff"
                | "rg"
                | "grep"
                | "sort"
        )
    )
}

// A distant command is weak evidence for an unfinished subcommand or
// operand. Prefer live files and require a second clue before copying it.
fn recall_allowed(ctx: &Context, base: &str, word: &str) -> bool {
    if matches!(
        base,
        "git"
            | "cargo"
            | "go"
            | "npm"
            | "pnpm"
            | "yarn"
            | "pip"
            | "pip3"
            | "uv"
            | "docker"
            | "podman"
            | "kubectl"
            | "systemctl"
            | "gh"
            | "apt"
            | "dnf"
    ) {
        return false;
    }
    let stem = word.trim_start_matches('-');
    if stem.len() < 2 && base.split_ascii_whitespace().count() < 3 {
        return false;
    }
    word.is_empty() || !ctx.files.iter().any(|s| s.starts_with(word))
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Kind {
    History,
    NpmScript,
    NpmDep,
    Crate,
    Feature,
    Binary,
    Make,
    PyScript,
    PyDep,
    GoDep,
    Current,
    Branch,
    Modified,
    ScreenPath,
    Service,
    Container,
    Pod,
    Nested,
    Directory,
}

impl Kind {
    fn accepts(self, base: &str) -> bool {
        use Kind::*;
        match self {
            History => false,
            NpmScript => matches!(base, "npm run" | "pnpm run" | "yarn run" | "bun run"),
            NpmDep => matches!(base, "npm ls" | "npm explain" | "pnpm why" | "yarn why"),
            Crate => matches!(base, "cargo tree -p" | "cargo tree -i" | "cargo info"),
            Feature => matches!(
                base,
                "cargo build --features"
                    | "cargo check --features"
                    | "cargo test --features"
                    | "cargo run --features"
            ),
            Binary => matches!(
                base,
                "cargo run --bin" | "cargo build --bin" | "cargo test --bin"
            ),
            Make => base == "make",
            PyScript => matches!(base, "poetry run" | "uv run"),
            PyDep => matches!(
                base,
                "pip show"
                    | "pip3 show"
                    | "python -m pip show"
                    | "python3 -m pip show"
                    | "uv pip show"
            ),
            GoDep => matches!(base, "go list" | "go list -m" | "go mod why"),
            Current => matches!(
                base,
                "git push origin" | "git push -u origin" | "git pull origin"
            ),
            Branch => matches!(
                base,
                "git checkout" | "git switch" | "git merge" | "git rebase" | "git diff" | "git log"
            ),
            Modified => matches!(
                base,
                "git add" | "git diff" | "git add --" | "git diff --" | "git status --"
            ),
            ScreenPath | Nested => path_position(base) && !matches!(base, "cd" | "pushd"),
            Directory => path_position(base),
            Service => matches!(base, "systemctl status" | "systemctl cat" | "journalctl -u"),
            Container => matches!(
                base,
                "docker logs"
                    | "docker inspect"
                    | "docker logs -f"
                    | "podman logs"
                    | "podman inspect"
            ),
            Pod => matches!(base, "kubectl logs" | "kubectl describe pod"),
        }
    }
}

#[derive(Clone, Default)]
pub struct Catalog(BTreeMap<Kind, Vec<String>>);

impl Catalog {
    pub fn add(&mut self, kind: Kind, name: &str) {
        use Kind::*;
        let safe = match kind {
            NpmScript => name.len() <= 96 && name.split(':').all(atom),
            NpmDep if name.starts_with('@') => name.contains('/') && path_ok(&name[1..]),
            Current | Branch | Modified | ScreenPath | Nested | Directory | GoDep => path_ok(name),
            _ => atom(name),
        };
        if !safe || !clean(name) {
            return;
        }
        let entries = self.0.entry(kind).or_default();
        if entries.len() < 256 && !entries.iter().any(|s| s == name) {
            entries.push(name.to_string());
        }
    }

    pub fn screen(ctx: &Context) -> Self {
        let mut out = Self::default();
        let prior = ctx.history.first().map_or("", String::as_str);
        for row in &ctx.output {
            let fields: Vec<_> = row.split_whitespace().collect();
            if fields.len() > 1 && !ctx.failed {
                match prior {
                    "docker ps" | "docker ps -a" | "podman ps" if !row.contains("NAMES") => {
                        let id = fields[0];
                        if (6..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())
                        {
                            out.add(Kind::Container, id);
                            out.add(Kind::Container, fields.last().unwrap());
                        }
                    }
                    "kubectl get pods" | "kubectl get po" if fields[0] != "NAME" => {
                        out.add(Kind::Pod, fields[0])
                    }
                    _ => (),
                }
            }
            for field in fields {
                let word = field.trim_matches(['\'', '"', ',', '(', ')', '[', ']', '`']);
                if let Some(service) = word.strip_suffix(".service")
                    && atom(service)
                {
                    out.add(Kind::Service, word)
                }
                // Compiler and test diagnostics such as src/helpers.rs:12:7.
                let path = word
                    .split(':')
                    .next()
                    .unwrap_or("")
                    .trim_start_matches("./");
                if path.contains('.') && path != word && !word.contains("://") {
                    out.add(Kind::ScreenPath, path);
                }
            }
        }
        out
    }
}

#[derive(Clone, Default)]
pub struct Sources {
    pub history: Option<Arc<Mutex<History>>>,
    pub project: Arc<Catalog>,
    pub git: Arc<Catalog>,
    pub screen: Arc<Catalog>,
    pub nested: Arc<Catalog>,
}

const RANKER: &[u8] = include_bytes!("../../model/source.bin");
impl Sources {
    pub fn choices(&self, ctx: &Context, line: &str) -> Vec<(String, [u8; 12])> {
        if !eligible(line)
            || !line.is_ascii()
            || line.contains([
                ';', '|', '&', '>', '<', '(', ')', '$', '`', '\\', '#', '"', '\'',
            ])
        {
            return vec![];
        }
        let Some((base, word)) = line.rsplit_once(' ') else {
            return vec![];
        };
        let stem = word.strip_prefix("./").unwrap_or(word);
        let mut options = BTreeMap::new();
        let mut offer = |suffix: &str, kind: Kind, n: usize, age: u64| {
            if suffix.is_empty() || !safe_suffix(line, suffix) {
                return;
            }
            let recent = ctx.history.first().map_or("", String::as_str);
            let features = [
                kind as u8,
                stem.len() as u8,
                line.len() as u8,
                suffix.len() as u8,
                n.min(255) as u8,
                age.min(255) as u8,
                ctx.failed as u8,
                stem.contains('/') as u8,
                suffix.contains(' ') as u8,
                (recent.split_whitespace().next() == base.split_whitespace().next()) as u8,
                (suffix.contains('/') || suffix.contains('.')) as u8,
                (suffix.starts_with('-') || suffix.starts_with('_')) as u8,
            ];
            options.entry(suffix.to_owned()).or_insert(features);
        };
        if !stem.is_empty() && !stem.starts_with(['-', '.']) {
            for catalog in [&self.nested, &self.git, &self.project, &self.screen] {
                for (&kind, values) in &catalog.0 {
                    if !kind.accepts(base) || (word != stem && !path_position(base)) {
                        continue;
                    }
                    if kind == Kind::ScreenPath
                        && (stem.len() < 2 || ctx.files.iter().any(|s| s.starts_with(stem)))
                    {
                        continue;
                    }
                    let hits = values.iter().filter_map(|s| s.strip_prefix(stem));
                    let n = hits.clone().count();
                    if n > 20 {
                        continue;
                    }
                    for suffix in hits {
                        if suffix.is_empty() {
                            return vec![];
                        }
                        offer(suffix, kind, n, 0);
                    }
                }
            }
        }
        if let Some(index) = &self.history
            && recall_allowed(ctx, base, word)
            && !ctx.history.iter().any(|s| s.starts_with(line))
            && let Ok(table) = index.try_lock()
        {
            let hits = table.matches(line);
            for &(cmd, age) in &hits {
                offer(&cmd[line.len()..], Kind::History, hits.len(), age);
            }
        }
        options.into_iter().collect()
    }

    pub fn predict(&self, ctx: &Context, line: &str) -> Option<String> {
        let mut scored = self
            .choices(ctx, line)
            .into_iter()
            .map(|(s, f)| (crate::compact::forest(RANKER, &f), s))
            .collect::<Vec<_>>();
        scored.sort_unstable();
        let (best, suffix) = scored.pop()?;
        if best < 6000 || scored.last().is_some_and(|(next, _)| best - next < 1200) {
            return None;
        }
        Some(suffix)
    }
}
