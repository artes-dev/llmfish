//! Bounded candidate generation and a small gradient-boosted regression model.
//! A distilled character network handles gaps in the ranked candidates.
mod bindings;
mod generator;
mod sequence;
mod signals;
use crate::{Context, context::safe_suffix};
pub use signals::training_vectors;
use std::{cmp::Reverse, collections::BTreeMap};

const SYNTAX: &[u8] = include_bytes!("../model/syntax.bin");
const ENDINGS: &str = include_str!("../model/endings.tsv");
const TEACHER: &str = include_str!("../model/teacher.tsv");
const TRANSITIONS: &str = include_str!("../model/transitions.tsv");
const PATTERNS: &str = include_str!("../model/patterns.tsv");
const TREES: &[u8] = include_bytes!("../model/ranker.bin");

pub struct Model {
    syntax: Vec<(Box<str>, u8)>,
    fragments: Pairs,
    transitions: Pairs,
    teacher: Pairs,
    generator: generator::Generator,
    sequence: sequence::Decoder,
}

#[derive(Default)]
struct Evidence {
    mass: u8,
    history: u8,
    argument: u8,
    file: bool,
    directory: bool,
    screen: bool,
    contextual: bool,
    pattern: u8,
    ending: bool,
}

fn head(command: &str) -> &str {
    let first = command.split(' ').next().unwrap_or_default();
    match first {
        "git" | "docker" | "sudo" | "cargo" | "npm" | "pip" => command
            .match_indices(' ')
            .nth(1)
            .map_or(command, |(i, _)| &command[..i]),
        _ => first,
    }
}

mod arguments;
use arguments::{bind, contextual, plain, recovery};

fn compatible(command: &str, name: &str) -> bool {
    match command {
        "python" | "python3" => name.ends_with(".py"),
        "node" => name.ends_with(".js"),
        "bash" | "sh" | "./" => name.ends_with(".sh"),
        "cd" | "pushd" => name.ends_with('/'),
        "cat" | "less" | "head" | "tail" | "bat" | "wc" | "vim" | "nano" => !name.ends_with('/'),
        _ => false,
    }
}

pub(crate) fn project(command: &str, ctx: &Context) -> bool {
    let marker = match command {
        "cargo" => "Cargo.toml",
        "npm" | "yarn" | "pnpm" => "package.json",
        "make" => "Makefile",
        "cmake" => "CMakeLists.txt",
        "go" => "go.mod",
        "docker" => "Dockerfile",
        "uv" | "pytest" | "python" | "python3" => "pyproject.toml",
        _ => return false,
    };
    ctx.files.iter().any(|s| s == marker)
}

type Pairs = BTreeMap<(&'static str, &'static str), u8>;

fn pairs(data: &'static str) -> Pairs {
    data.lines()
        .map(|row| {
            let (pair, score) = row.rsplit_once('\t').unwrap();
            (pair.split_once('\t').unwrap(), score.parse().unwrap())
        })
        .collect()
}

impl Model {
    pub fn load() -> Self {
        // Each sorted entry reuses a byte prefix of the previous ASCII command.
        let mut syntax = Vec::new();
        let mut text = String::new();
        let mut data = SYNTAX;
        while !data.is_empty() {
            let shared = data[0] as usize;
            let (tail, rest) = data[3..].split_at(data[1] as usize);
            assert!(shared <= text.len() && !tail.is_empty() && tail.is_ascii());
            text.truncate(shared);
            text.push_str(std::str::from_utf8(tail).unwrap());
            syntax.push((Box::from(text.as_str()), data[2]));
            data = rest;
        }
        Self {
            syntax,
            fragments: pairs(include_str!("../model/fragments.tsv")),
            transitions: pairs(TRANSITIONS),
            teacher: pairs(TEACHER),
            generator: generator::Generator::load(),
            sequence: sequence::Decoder::load(),
        }
    }

    fn candidates(&self, ctx: &Context, line: &str) -> BTreeMap<String, Evidence> {
        let mut options = BTreeMap::<String, Evidence>::new();
        let (base, word) = line.rsplit_once(' ').unwrap_or(("", line));
        let cmd = line.split(' ').next().unwrap_or_default();
        let prev = ctx.history.first().map_or("", |s| head(s));
        // Allow the same syntax behind a command wrapper.
        let query = ["sudo ", "time ", "env "]
            .iter()
            .find_map(|p| line.strip_prefix(p))
            .filter(|q| q.len() >= 2)
            .unwrap_or(line);
        let wrapper = &line[..line.len() - query.len()];
        let start = self
            .syntax
            .partition_point(|(text, _)| text.as_ref() <= query);
        let mut syntax: Vec<_> = self.syntax[start..]
            .iter()
            .map(|(text, mass)| (text.as_ref(), *mass))
            .take_while(|(text, _)| text.starts_with(query))
            .filter(|(text, _)| {
                // Let teacher-supported read-only forms finish a known command.
                if matches!(
                    *text,
                    "ls -la"
                        | "ls -a"
                        | "git remote -v"
                        | "git log --oneline"
                        | "git log --oneline -5"
                        | "df -h"
                        | "du -sh"
                ) && self.teacher.contains_key(&(prev, text))
                    && query.contains(' ')
                {
                    return true;
                }
                // Require an explicit '-' before adding a switch, and never
                // invent options to recursive removal commands.
                let suffix = &text[query.len()..];
                !suffix.contains(" -")
                    && !(word.is_empty() && suffix.starts_with('-'))
                    && !matches!(
                        query.split(' ').next(),
                        Some("rm" | "rmdir" | "shred" | "kill" | "dd")
                    )
            })
            .collect();
        if syntax.len() > 16 {
            syntax.select_nth_unstable_by_key(16, |(text, mass)| (Reverse(*mass), *text));
            syntax.truncate(16);
        }
        for (text, mass) in syntax {
            options.entry(format!("{wrapper}{text}")).or_default().mass = mass;
        }
        if word.starts_with("--") && word.len() >= 4 {
            for flag in ["--version", "--help"] {
                if flag.starts_with(word) && flag != word {
                    options.entry(format!("{base} {flag}")).or_default().mass = 38;
                }
            }
        }
        // Strong transitions can be outside the top lexical results.
        for (&(_, next), &confidence) in self
            .transitions
            .range((prev, "")..)
            .take_while(|((key, _), _)| *key == prev)
        {
            if confidence >= 20 && next.starts_with(line) && next.len() > line.len() {
                options.entry(next.to_owned()).or_default();
            }
        }
        for (i, entry) in ctx.history.iter().enumerate().rev() {
            if entry.starts_with(line) && entry.len() > line.len() {
                options.entry(entry.clone()).or_default().history = 20 - i as u8;
            }
        }
        if let Some(fix) = recovery(ctx, line)
            && fix.starts_with(line)
            && fix.len() > line.len()
        {
            options.entry(fix).or_default().contextual = true;
        }
        let mut relations = contextual(ctx, line);
        relations.sort_unstable();
        relations.dedup();
        if relations.len() == 1 {
            options
                .entry(relations.pop().unwrap())
                .or_default()
                .contextual = true;
        }
        if !ctx.files.is_empty() {
            for row in PATTERNS.lines() {
                let (pattern, support) = row.split_once('\t').unwrap();
                if pattern.starts_with(cmd)
                    && (!pattern.starts_with("chmod ") || line.starts_with("chmod "))
                    && let Some(text) = bind(pattern, ctx, line)
                {
                    let entry = options.entry(text).or_default();
                    entry.pattern = support.parse::<u16>().unwrap().min(255) as u8;
                }
            }
        }
        // The first operand is an output archive, so an existing path is
        // not a filename completion. Prefer a fresh name plus its source.
        if matches!(base, "tar czf" | "tar -czf" | "tar -czvf") {
            return options;
        }
        let local = word.strip_prefix("./");
        if (base.is_empty() && local.is_none())
            || word.starts_with('-')
            || matches!(base, "sudo" | "time" | "env")
        {
            return options;
        }
        let stem = local.unwrap_or(word);
        let before = &line[..line.len() - stem.len()];
        let dirs_only = matches!(cmd, "cd" | "pushd" | "rmdir");
        if !stem.is_empty()
            || dirs_only
            || matches!(
                cmd,
                "cat"
                    | "less"
                    | "head"
                    | "tail"
                    | "bat"
                    | "wc"
                    | "vim"
                    | "nano"
                    | "python"
                    | "python3"
                    | "node"
                    | "bash"
                    | "sh"
            )
        {
            for file in &ctx.files {
                let name = file.trim_end_matches('/');
                if !name.starts_with(stem)
                    || name == stem
                    || name.starts_with('-')
                    || (dirs_only && !file.ends_with('/'))
                {
                    continue;
                }
                let target = if matches!(cmd, "mv" | "cp") && base.contains(' ') {
                    file.as_str()
                } else {
                    name
                };
                let item = options.entry(format!("{before}{target}")).or_default();
                item.file = true;
                if ctx
                    .history
                    .first()
                    .is_some_and(|s| s.split_whitespace().last() == Some(name))
                {
                    item.argument = 6;
                }
                item.directory = file.ends_with('/');
            }
        }
        if stem.is_empty() || local.is_some() {
            return options;
        }
        // Fill a partially typed extension only when no directory entry fits.
        if let Some((name, ext)) = stem.rsplit_once('.')
            && plain(stem)
            && !ctx.files.iter().any(|file| file.starts_with(stem))
            && !name.is_empty()
            && !name.ends_with('/')
            && matches!(
                cmd,
                "cat"
                    | "less"
                    | "head"
                    | "tail"
                    | "wc"
                    | "vim"
                    | "nano"
                    | "touch"
                    | "python"
                    | "python3"
                    | "node"
                    | "sh"
                    | "bash"
                    | "ls"
                    | "file"
            )
            && let Some(tail) = ENDINGS.lines().find_map(|row| {
                let (start, end) = row.split_once('\t')?;
                (ext == start).then_some(end)
            })
        {
            options.entry(format!("{line}{tail}")).or_default().ending = true;
        }
        let extends = |s: &str| s.starts_with(word) && s != word && plain(s);
        for (i, entry) in ctx.history.iter().take(6).enumerate().rev() {
            for name in entry
                .split_whitespace()
                .skip(1)
                .filter(|s| extends(s) && !dirs_only)
            {
                options
                    .entry(format!("{before}{name}"))
                    .or_default()
                    .argument = 6 - i as u8;
            }
        }
        if word.len() >= 2 {
            for token in ctx.output.iter().flat_map(|s| s.split_whitespace()) {
                let name = token.trim_matches(['\'', '"', ',', ':']);
                if extends(name) && (!dirs_only || name.ends_with('/')) {
                    options.entry(format!("{before}{name}")).or_default().screen = true;
                }
            }
        }
        options
    }

    /// One feature schema for offline fitting and online scoring. The model
    /// never sees the target or a string identifier for a command or user.
    pub fn features(&self, ctx: &Context, line: &str) -> Vec<(String, [u8; 29])> {
        if !crate::context::eligible(line) {
            return Vec::new();
        }
        let options = self.candidates(ctx, line);
        let max_mass = options.values().map(|v| v.mass).max().unwrap_or(0);
        let count =
            |f: fn(&Evidence) -> bool| options.values().filter(|v| f(v)).count().min(255) as u8;
        let files = count(|v| v.file);
        let newest = options.values().map(|v| v.history).max().unwrap_or(0);
        let repeats = count(|v| v.history != 0);
        let total = options.len().min(255) as u8;
        let word = line.rsplit(' ').next().unwrap_or_default();
        let prev = ctx.history.first().map_or("", |s| head(s));
        let complete = self
            .syntax
            .binary_search_by(|(key, _)| key.as_ref().cmp(line))
            .is_ok()
            || ctx.files.iter().any(|s| s.trim_end_matches('/') == word)
            || ctx.history.iter().any(|s| s == line);
        options
            .into_iter()
            .filter_map(|(text, v)| {
                let suffix = &text[line.len()..];
                if !safe_suffix(line, suffix) {
                    return None;
                }
                let command = text.split(' ').next().unwrap_or_default();
                let last = text.rsplit(' ').next().unwrap_or_default();
                let next = head(&text);
                let transition = self.transitions.get(&(prev, next)).copied().unwrap_or(0);
                let features = [
                    line.len() as u8,
                    word.len() as u8,
                    suffix.len() as u8,
                    line.contains(' ') as u8,
                    word.starts_with('-') as u8,
                    suffix.contains(' ') as u8,
                    suffix.starts_with(' ') as u8,
                    complete as u8,
                    v.mass,
                    max_mass - v.mass,
                    total,
                    v.history,
                    repeats,
                    v.argument,
                    v.file as u8,
                    files,
                    v.directory as u8,
                    v.screen as u8,
                    (v.directory && matches!(command, "cd" | "pushd")
                        || (!v.directory && compatible(command, last))) as u8,
                    last.contains('.') as u8,
                    ctx.failed as u8,
                    v.contextual as u8,
                    transition,
                    project(command, ctx) as u8,
                    (last == ctx.directory) as u8,
                    v.pattern,
                    (v.history > 0 && v.history == newest) as u8,
                    self.teacher
                        .get(&(prev, text.as_str()))
                        .copied()
                        .unwrap_or(0),
                    v.ending as u8,
                ];
                Some((suffix.to_owned(), features))
            })
            .collect()
    }

    // Command-specific word frequencies back off to a shared suffix vocabulary.
    // An unambiguous prefix is useful even if the network would stop mid-word.
    fn fragment<'a>(&'a self, command: &'a str, word: &'a str) -> Option<&'a str> {
        let stem = word.rsplit('/').next()?;
        if stem.len() < 2 || !stem.is_ascii() || stem == "--" || stem.starts_with('.') {
            return None;
        }
        let path = word.contains('/');
        for key in [command, if path { "/" } else { "*" }] {
            if key == "*" && (stem.len() < 3 || stem.starts_with('-')) {
                continue;
            }
            let mut shared: Option<&str> = None;
            let mut common_len = 0;
            let mut total = 0;
            let mut best = ("", 0);
            for (&(tool, name), &weight) in self.fragments.range((key, stem)..) {
                if tool != key || !name.starts_with(stem) {
                    break;
                }
                if name == stem {
                    return None;
                }
                if let Some(first) = shared {
                    common_len = common_len.min(
                        name.bytes()
                            .zip(first.bytes())
                            .take_while(|(a, b)| a == b)
                            .count(),
                    );
                } else {
                    shared = Some(name);
                    common_len = name.len();
                }
                total += u32::from(weight);
                if weight > best.1 {
                    best = (name, weight);
                }
            }
            if common_len > stem.len() && (stem.len() >= 3 || key == command) {
                return Some(&best.0[stem.len()..common_len]);
            }
            if best.1 > 0 && u32::from(best.1) * 100 >= total * if key == command { 55 } else { 75 }
            {
                return Some(&best.0[stem.len()..]);
            }
        }
        None
    }

    pub fn baseline(&self, ctx: &Context, line: &str, stale: &impl Fn() -> bool) -> Option<String> {
        let options = self.features(ctx, line);
        self.preferred(ctx, line, stale, &options)
    }

    fn preferred(
        &self,
        ctx: &Context,
        line: &str,
        stale: &impl Fn() -> bool,
        options: &[(String, [u8; 29])],
    ) -> Option<String> {
        let best = options
            .iter()
            .map(|(suffix, features)| (score(features), suffix, features))
            .max_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
        if let Some((value, suffix, features)) = best
            && value >= threshold(features)
        {
            return Some(suffix.clone());
        }
        let command = line.split(' ').next()?;
        let word = line.rsplit(' ').next()?;
        let known = |s: &str| {
            self.syntax
                .binary_search_by(|(key, _)| key.as_ref().cmp(s))
                .is_ok()
        };
        // Only generate within a known program. Suppress commands where a
        // guessed operand or option has particularly high consequences.
        if !line.contains(' ')
            || line.ends_with(['\'', '"'])
            || word.starts_with('.')
            || word.contains("/.")
            || !known(command)
            || known(line)
            || line.split_whitespace().any(|w| {
                matches!(
                    w,
                    "install"
                        | "uninstall"
                        | "publish"
                        | "deploy"
                        | "delete"
                        | "remove"
                        | "destroy"
                        | "purge"
                        | "reset"
                        | "prune"
                )
            })
            || matches!(
                command,
                "sudo"
                    | "su"
                    | "rm"
                    | "rmdir"
                    | "dd"
                    | "kill"
                    | "shred"
                    | "chmod"
                    | "chown"
                    | "mv"
                    | "cp"
                    | "ssh"
                    | "curl"
                    | "wget"
                    | "scp"
                    | "rsync"
                    | "mount"
                    | "umount"
                    | "truncate"
                    | "mkfs"
                    | "xargs"
                    | "eval"
                    | "exec"
                    | "bash"
                    | "sh"
                    | "env"
                    | "export"
                    | "set"
            )
            || line.contains([';', '|', '&', '>', '<', '(', ')', '$', '`', '\\', '#'])
            || ctx.history.iter().any(|h| h == line)
            || ctx.files.iter().any(|s| s.trim_end_matches('/') == word)
            || (matches!(command, "cat" | "cd" | "less" | "vim" | "nano" | "ls")
                && !word.contains(['/', '.'])
                && !word.starts_with('-'))
        {
            return None;
        }
        let confidence = if word.starts_with('-') && word.len() >= 3 || project(command, ctx) {
            0.66
        } else if word.len() < 2 {
            0.86
        } else {
            0.80
        };
        let fragment = self.fragment(command, word);
        let suffix = match fragment {
            Some(text) if word.starts_with('-') || word.len() >= 3 => text.to_owned(),
            _ => self
                .generator
                .generate(ctx, line, confidence, stale)
                .or_else(|| fragment.map(str::to_owned))?,
        };
        // Prefer the common word stem. A guessed extension or an index is
        // especially costly when the user has supplied neither.
        let suffix = if word.starts_with('-') {
            suffix.as_str()
        } else {
            let boundary = suffix
                .find([' ', '.', '_', '-', '/'])
                .unwrap_or(suffix.len());
            if boundary > 0 {
                &suffix[..boundary]
            } else {
                suffix.as_str()
            }
        };
        let full = format!("{line}{suffix}");
        if matches!(command, "git" | "docker" | "npm" | "cargo" | "pip")
            && !known(head(&full))
            && !word.starts_with('-')
        {
            return None;
        }
        if full.split_whitespace().any(|s| {
            matches!(
                s,
                "delete"
                    | "remove"
                    | "destroy"
                    | "purge"
                    | "reset"
                    | "prune"
                    | "uninstall"
                    | "--force"
                    | "--recursive"
                    | "--purge"
                    | "--no-preserve-root"
                    | "--insecure"
                    | "--no-verify"
                    | "--no-check-certificate"
                    | "--hard"
                    | "--delete"
            )
        }) {
            return None;
        }
        safe_suffix(line, suffix).then(|| suffix.to_owned())
    }
}

// Utility is calibrated differently for a grounded continuation and a guess.
fn threshold(f: &[u8; 29]) -> i32 {
    if f[7] != 0 && f[11] == 0 && f[21] == 0 {
        4200 // already complete
    } else if f[21] != 0 || f[11] != 0 || (f[14] != 0 && f[15] == 1) {
        1750 // context match or unique file
    } else if f[4] != 0 || f[23] != 0 || f[27] >= 20 {
        2100 // typed switch, project marker or strong v5 prior
    } else if f[1] < 2 && f[10] >= 4 {
        3200 // several alternatives for a short word
    } else {
        2650
    }
}

// Trees are stored in preorder. Each four-byte node is a feature index,
// split threshold and relative right-child offset, or a signed leaf value
// in units of 1/10000. The first byte of each tree is its node count.
fn score(features: &[u8]) -> i32 {
    forest(TREES, features)
}

pub(crate) fn forest(mut trees: &[u8], features: &[u8]) -> i32 {
    let mut sum = 0;
    while let Some((&size, rest)) = trees.split_first() {
        let (tree, remaining) = rest.split_at(size as usize * 4);
        trees = remaining;
        let mut node = 0;
        loop {
            let index = tree[node] as usize;
            let value = i16::from_le_bytes([tree[node + 2], tree[node + 3]]);
            if index == 255 {
                sum += i32::from(value);
                break;
            }
            node += if features[index] <= tree[node + 1] {
                4
            } else {
                4 * value as usize
            };
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_is_sorted_and_the_ensemble_is_complete() {
        let model = Model::load();
        assert_eq!(model.syntax.len(), 24054);
        assert!(!model.teacher.is_empty());
        assert!(model.syntax.windows(2).all(|p| p[0].0 < p[1].0));
        let mut data = TREES;
        let mut trees = 0;
        let mut used = [false; 29];
        while let Some((&count, rest)) = data.split_first() {
            assert!(count > 0);
            let (tree, next) = rest.split_at(count as usize * 4);
            for (i, node) in tree.as_chunks::<4>().0.iter().enumerate() {
                if node[0] != 255 {
                    let right = u16::from_le_bytes([node[2], node[3]]) as usize;
                    assert!(right > 1 && i + right < count as usize);
                    used[node[0] as usize] = true;
                }
            }
            trees += 1;
            data = next;
        }
        assert_eq!(trees, 81);
        assert!(used[27] && used[28], "expected both v5-derived features");
    }
}
