//! Context-conditioned beam search and a utility model shared by replay and Fish.
use super::{
    Model, Pairs, forest,
    generator::{Dense, matrix},
    head, pairs, safe_suffix, score,
    signals::{Signals, length},
};
use crate::Context;
use std::{cmp::Reverse, collections::BTreeMap};

const NETWORK: &[u8] = include_bytes!("../../model/context.bin");
const UTILITY: &[u8] = include_bytes!("../../model/utility.bin");
const WIDTH: usize = 3;
// Offsets into the feature vector written by choices().
const BASELINE: usize = 0;
const SHORTER: usize = 3;
const BINDING: usize = 65;
const CHAR_STOP: usize = 20;
const LENGTH_STOP: usize = 24;
const MIN_UTILITY: i32 = -1500;

pub(super) struct Decoder {
    embedding: Vec<f32>,
    first: Dense<256, 160>,
    second: Dense<160, 128>,
    last: Dense<128, 111>,
    words: Pairs,
    routes: Pairs,
    pieces: Pairs,
}

fn softmax(row: &mut [f32]) {
    let top = row.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut sum = 0.;
    for p in row.iter_mut() {
        *p = (*p - top).exp();
        sum += *p
    }
    for p in row {
        *p /= sum;
    }
}

struct Next([f32; 111]);
impl Next {
    fn stop(&self) -> f32 {
        self.0[0]
    }
    fn distance(&self, n: usize) -> f32 {
        self.0[96 + length(n)]
    }
    fn copy(&self, i: usize) -> f32 {
        self.0[104 + i]
    }
    fn byte(&self, b: u8) -> f32 {
        self.0[usize::from(b - 31)]
    }
}

#[derive(Default, Clone)]
struct Path {
    suffix: String,
    cost: f32,
    low: f32,
    steps: u8,
    source: u8,
    matches: u8,
    copy: f32,
}

impl Path {
    fn extend(&self, edge: &str, p: f32) -> Self {
        let mut next = self.clone();
        next.suffix.push_str(edge);
        next.steps += 1;
        next.cost -= p.max(1e-8).ln();
        next.low = self.low.min(p);
        next
    }
}

#[derive(Default)]
struct Evidence {
    syntax: Option<[u8; 29]>,
    path: Option<Path>,
    end: f32,
    frequency: u8,
    share: f32,
    specificity: u8,
    relation: bool,
    route: u8,
    prior: u8,
    binding: bool,
    piece: u8,
}
type Pool = BTreeMap<String, Evidence>;

fn blocked(command: &str) -> bool {
    matches!(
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
            | "source"
            | "doas"
    )
}

pub(super) fn restricted(word: &str) -> bool {
    word.starts_with("--force")
        || word.starts_with("--no-")
        || matches!(
            word,
            "sudo"
                | "install"
                | "uninstall"
                | "publish"
                | "deploy"
                | "delete"
                | "remove"
                | "destroy"
                | "purge"
                | "reset"
                | "prune"
                | "clean"
                | "erase"
                | "format"
                | "kill"
                | "shutdown"
                | "wipe"
                | "--exec"
                | "--privileged"
                | "--overwrite"
                | "--recursive"
                | "--purge"
                | "--no-preserve-root"
                | "--insecure"
                | "--no-verify"
                | "--no-check-certificate"
                | "--hard"
                | "--delete"
                | "-rf"
                | "-fr"
                | "-f"
        )
}

fn file_operand(command: &str) -> bool {
    matches!(
        command,
        "cat"
            | "less"
            | "head"
            | "tail"
            | "bat"
            | "wc"
            | "ls"
            | "file"
            | "stat"
            | "du"
            | "cd"
            | "pushd"
            | "vim"
            | "nano"
            | "more"
            | "diff"
            | "sort"
            | "uniq"
            | "cut"
            | "grep"
            | "rg"
    )
}

fn copy_position(before: &str) -> bool {
    let cmd = before.split(' ').next().unwrap_or_default();
    file_operand(cmd)
        || matches!(
            before,
            "git add"
                | "git checkout"
                | "git switch"
                | "git merge"
                | "docker logs"
                | "docker inspect"
                | "kubectl logs"
                | "kubectl describe pod"
                | "journalctl -u"
                | "systemctl status"
        )
}

impl Decoder {
    pub(super) fn load() -> Self {
        let mut data = NETWORK.strip_prefix(b"LFC1").expect("bad contextual model");
        let decoder = Self {
            embedding: matrix(&mut data, 16480 * 8),
            first: Dense::read(&mut data),
            second: Dense::read(&mut data),
            last: Dense::read(&mut data),
            words: pairs(include_str!("../../model/lexemes.tsv")),
            routes: pairs(include_str!("../../model/routes.tsv")),
            pieces: pairs(include_str!("../../model/subwords.tsv")),
        };
        assert!(data.is_empty());
        decoder
    }
    fn next(&self, signals: &Signals, line: &str) -> Next {
        let mut input = [0.; 256];
        for (dest, index) in input
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .zip(signals.encode(line))
        {
            let start = index as usize * 8;
            dest.copy_from_slice(&self.embedding[start..start + 8]);
        }
        let hidden = self.first.forward(&input, true);
        let hidden = self.second.forward(&hidden, true);
        let mut scores = self.last.forward(&hidden, false);
        softmax(&mut scores[..96]);
        softmax(&mut scores[96..104]);
        softmax(&mut scores[104..]);
        Next(scores)
    }

    // Back off from the preceding argument to the program and then common
    // word components. Only propose continuations of the user's own word.
    fn lexemes(&self, line: &str, pool: &mut Pool) {
        let Some((base, word)) = line.rsplit_once(' ') else {
            return;
        };
        let cmd = base.split(' ').next().unwrap_or_default();
        let arg = base.rsplit(' ').next().unwrap_or_default();
        let component = word
            .rsplit(['/', '_', '.', ':', '=', '-', '"', '\''])
            .next()
            .unwrap_or_default();
        // Complete a recognized component even inside an unfamiliar CLI.
        for stem in [word, component] {
            if stem.len() >= 2
                && !stem.starts_with('.')
                && let Some((&(name, tail), &confidence)) = self.pieces.range((stem, "")..).next()
                && name == stem
                && (!word.starts_with('-') || (word == stem && word.starts_with("--")))
            {
                pool.entry(tail.to_string()).or_default().piece = confidence;
            }
        }
        let pair = format!("{cmd} {arg}");
        for (level, key, stem) in [
            (4, pair.as_str(), word),
            (3, cmd, word),
            (2, "*", word),
            (1, "/", component),
        ] {
            if stem.len() < 2 || stem == "--" || (level < 3 && stem.len() < 3) {
                continue;
            }
            let mut counts = Vec::new();
            let mut total = 0u32;
            for (&(k, name), &frequency) in self.words.range((key, stem)..).take(128) {
                if k != key || !name.starts_with(stem) {
                    break;
                }
                total += u32::from(frequency);
                if name.len() > stem.len() && !restricted(name) {
                    counts.push((Reverse(frequency), name))
                }
            }
            counts.sort_unstable();
            for (Reverse(freq), name) in counts.into_iter().take(2) {
                let suffix = &name[stem.len()..];
                let evidence = pool.entry(suffix.to_string()).or_default();
                if evidence.specificity == 0 {
                    evidence.specificity = level;
                    evidence.share = freq as f32 / total as f32;
                    evidence.frequency = freq;
                }
            }
        }
    }

    fn routes(&self, ctx: &Context, line: &str, pool: &mut Pool) {
        let prev = ctx.history.first().map_or("", |s| head(s));
        for key in ["*", prev] {
            for (&(first, full), &count) in self.routes.range((key, line)..) {
                if first != key || !full.starts_with(line) {
                    break;
                }
                if full == line || (key == "*" && !line.contains(' ')) {
                    continue;
                }
                if !line.contains(' ') && (line.len() < 3 || full.starts_with("git stash")) {
                    continue;
                }
                let entry = pool.entry(full[line.len()..].to_owned()).or_default();
                if key == "*" {
                    entry.prior = count;
                } else {
                    entry.route = count;
                }
            }
        }
    }

    fn beam(
        &self,
        signals: &Signals,
        line: &str,
        start: &Next,
        pool: &mut Pool,
        stale: &impl Fn() -> bool,
    ) {
        let mut active = vec![Path {
            low: 1.,
            ..Path::default()
        }];
        for depth in 0..36 {
            if active.is_empty() || stale() {
                break;
            }
            let mut expanded = Vec::new();
            for path in active {
                let text = format!("{line}{}", path.suffix);
                let prediction;
                let next = if depth == 0 {
                    start
                } else {
                    prediction = self.next(signals, &text);
                    &prediction
                };
                let Some((before, word)) = text.rsplit_once(' ') else {
                    continue;
                };
                let mut best = 0.0_f32;
                for (index, &prob) in next.0[1..96].iter().enumerate() {
                    best = best.max(prob);
                    if prob < 0.055 || path.cost > 5.5 {
                        continue;
                    }
                    let c = index as u8 + 32;
                    if !c.is_ascii_alphanumeric() && !b" _-./:+=".contains(&c) {
                        continue;
                    }
                    if (c == b' ' && word.is_empty())
                        || (c == b'.' && (word.is_empty() || word.ends_with('/')))
                    {
                        continue;
                    }
                    expanded.push(path.extend(&(c as char).to_string(), prob));
                }
                if depth > 0
                    && !word.is_empty()
                    && (next.stop() > 0.015 || next.byte(b' ') > 0.18 || best < 0.67 || depth == 35)
                {
                    let entry = pool.entry(path.suffix.clone()).or_default();
                    if entry.path.as_ref().is_none_or(|p| p.cost > path.cost) {
                        entry.end = next.stop();
                        entry.path = Some(path.clone());
                    }
                }
                // An operand is one beam edge. Normalize its probability by
                // ambiguity within that source. Never copy into command position.
                if path.source == 0 && copy_position(before) && !word.starts_with('-') {
                    for (i, slot) in signals.slots.iter().enumerate() {
                        let p = next.copy(i + 1);
                        if p < 0.035 || (i == 4 && word.len() < 2) {
                            continue;
                        }
                        let mut matching = slot
                            .iter()
                            .filter_map(|s| s.strip_prefix(word))
                            .filter(|s| !s.is_empty());
                        let count = matching.clone().count();
                        if count == 0 || count > 4 {
                            continue;
                        }
                        for tail in &mut matching {
                            let mut copied = path.extend(tail, p / count as f32);
                            copied.source = i as u8 + 1;
                            copied.matches = count as u8;
                            copied.copy = p;
                            expanded.push(copied);
                        }
                    }
                }
            }
            expanded.retain(|p| p.cost < 6. && p.suffix.len() <= 128);
            expanded.sort_unstable_by(|a, b| a.cost.total_cmp(&b.cost));
            active = Vec::with_capacity(WIDTH);
            for p in expanded {
                if active.iter().all(|q: &Path| q.suffix != p.suffix) {
                    active.push(p);
                    if active.len() == WIDTH {
                        break;
                    }
                }
            }
        }
    }
}

fn scaled(p: f32) -> u8 {
    (p.clamp(0., 1.) * 255.).round() as u8
}

impl Model {
    #[cfg(feature = "terllm")]
    pub(crate) fn forecast(&self, ctx: &Context, line: &str) -> ([f32; 96], f32) {
        let prediction = self.sequence.next(&Signals::new(ctx), line);
        (
            prediction.0[..96].try_into().unwrap(),
            prediction.distance(0),
        )
    }

    fn knows(&self, s: &str) -> bool {
        self.syntax
            .binary_search_by(|(key, _)| key.as_ref().cmp(s))
            .is_ok()
    }

    fn permitted(&self, line: &str, suffix: &str, e: &Evidence) -> bool {
        let full = format!("{line}{suffix}");
        let cmd = line.split(' ').next().unwrap_or_default();
        let word = line.rsplit(' ').next().unwrap_or_default();
        if e.binding && !full.contains("/.") && safe_suffix(line, suffix) {
            return true;
        }
        if !safe_suffix(line, suffix)
            || suffix.ends_with(' ')
            || full.contains("/.")
            || full.split_whitespace().any(restricted)
        {
            return false;
        }
        if e.relation || e.syntax.is_some() || e.route > 0 || e.prior > 0 {
            return true;
        }
        if !line.contains(' ') || blocked(cmd) || word.starts_with('.') {
            return false;
        }
        if !self.knows(cmd)
            && !(e.piece > 0
                && word.len() >= 3
                && suffix.bytes().all(|b| b.is_ascii_alphanumeric()))
            && !(e.share >= 0.45
                && word.len() >= 3
                && (word.contains(['.', '/', '_']) || word.starts_with("--")))
        {
            return false;
        }
        if matches!(cmd, "git" | "docker" | "npm" | "cargo" | "pip") && !self.knows(head(&full)) {
            return false;
        }
        let changed = &full[line.len() - word.len()..];
        let copy = e.path.as_ref().is_some_and(|p| p.source != 0);
        if file_operand(cmd)
            && !word.starts_with('-')
            && !copy
            && !word.contains(['/', '.'])
            && !matches!(cmd, "head" | "tail" | "grep" | "rg" | "wc")
        {
            return false;
        }
        for (i, part) in changed.split(' ').enumerate() {
            if part.starts_with('.')
                || part.starts_with('-')
                    && !(i == 0
                        && word.starts_with('-')
                        && (e.specificity >= 2 || self.knows(&full) || e.piece > 0))
                    && !matches!(
                        part,
                        "--help"
                            | "--version"
                            | "--oneline"
                            | "-l"
                            | "-la"
                            | "-a"
                            | "-s"
                            | "-h"
                            | "-n"
                            | "-u"
                            | "-v"
                    )
            {
                return false;
            }
            if i > 0
                && !part.starts_with('-')
                && !self.knows(&full)
                && !(copy && part == full.rsplit(' ').next().unwrap_or_default())
                && !matches!(
                    part,
                    "origin"
                        | "main"
                        | "dev"
                        | "build"
                        | "test"
                        | "status"
                        | "logs"
                        | "run"
                        | "list"
                        | "all"
                        | "3"
                        | "5"
                        | "10"
                        | "20"
                )
            {
                return false;
            }
        }
        true
    }

    /// All features are computed from the typed prefix and its context only.
    /// Replay attaches the actual remaining command after this call returns.
    pub fn choices(
        &self,
        ctx: &Context,
        line: &str,
        stale: &impl Fn() -> bool,
    ) -> Vec<(String, Vec<u8>)> {
        if !crate::context::eligible(line) {
            return vec![];
        }
        let mut options = self.features(ctx, line);
        let baseline = self.preferred(ctx, line, stale, &options);
        if stale() {
            return vec![];
        }
        let mut pool = Pool::new();
        if let Some(suffix) = &baseline {
            pool.entry(suffix.clone()).or_default();
        }
        let command = line.split(' ').next().unwrap_or_default();
        let word = line.rsplit(' ').next().unwrap_or_default();
        let known = self.knows(command);
        let complete = self.knows(line)
            || ctx.history.iter().any(|s| s == line)
            || ctx.files.iter().any(|s| s.trim_end_matches('/') == word);
        let explore = !complete
            && line.is_ascii()
            && !blocked(command)
            && !word.starts_with('.')
            && !word.contains("/.")
            && !line.contains([';', '|', '&', '>', '<', '(', ')', '$', '`', '\\', '#'])
            && !line.split_whitespace().any(restricted);
        options.sort_by_cached_key(|(_, f)| Reverse(score(f)));
        for (i, (suffix, f)) in options.into_iter().enumerate() {
            if baseline.as_ref() == Some(&suffix) || (explore && i < 4 && score(&f) > 450) {
                pool.entry(suffix).or_default().syntax = Some(f);
            }
        }
        let signals = Signals::new(ctx);
        let start = self.sequence.next(&signals, line);
        if explore {
            self.sequence.lexemes(line, &mut pool);
            if !ctx.failed {
                self.sequence.routes(ctx, line, &mut pool);
            }
        }
        // For an unambiguous visible file in a single-input command,
        // decoding a second operand adds cost without useful evidence.
        let anchored = pool.values().filter_map(|v| v.syntax.as_ref()).any(|f| {
            f[14] != 0
                && f[15] == 1
                && f[18] != 0
                && !word.is_empty()
                && matches!(
                    command,
                    "cd" | "pushd" | "cat" | "less" | "vim" | "bat" | "nano" | "wc"
                )
        });
        if explore && known && line.contains(' ') && !anchored {
            self.sequence.beam(&signals, line, &start, &mut pool, stale);
        }
        if line.is_ascii() && !word.starts_with('.') && !word.contains("/.") {
            for s in super::bindings::proposals(ctx, line) {
                if safe_suffix(line, &s) {
                    pool.entry(s).or_default().binding = true;
                }
            }
        }
        if !complete && line.is_ascii() {
            // Re-rank *all* compatible bindings, including multi-argument
            // alternatives which previously lost out to the first path.
            for full in super::contextual(ctx, line) {
                if let Some(suffix) = full.strip_prefix(line)
                    && safe_suffix(line, suffix)
                    && (line.starts_with("sudo ") || !full.starts_with("sudo "))
                {
                    pool.entry(suffix.to_owned()).or_default().relation = true;
                }
            }
        }
        if stale() {
            return vec![];
        }
        let initial = baseline.as_deref().unwrap_or_default();
        let count = pool.len().min(255) as u8;
        let peak = start.0[..96].iter().copied().fold(0., f32::max);
        let choice = start.0[96..104]
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        pool.into_iter()
            .filter_map(|(suffix, e)| {
                let old = initial == suffix;
                if !old && !self.permitted(line, &suffix, &e) {
                    return None;
                }
                let first = suffix.as_bytes()[0];
                let original = e
                    .syntax
                    .as_ref()
                    .map_or(0, |f| score(f).clamp(0, 10000) / 40);
                let path = e.path.as_ref();
                let mut f = vec![
                    old as u8,
                    original as u8,
                    (suffix.starts_with(initial) && !initial.is_empty()) as u8,
                    initial.starts_with(&suffix) as u8,
                    initial.len() as u8,
                    count,
                    line.len() as u8,
                    word.len() as u8,
                    suffix.len() as u8,
                    suffix.contains(' ') as u8,
                    suffix.starts_with(' ') as u8,
                    word.starts_with('-') as u8,
                    word.contains('/') as u8,
                    word.contains('.') as u8,
                    complete as u8,
                    known as u8,
                    ctx.failed as u8,
                    ctx.files.len() as u8,
                    ctx.history.len() as u8,
                    ctx.output.len() as u8,
                    scaled(start.stop()),
                    scaled(start.byte(first)),
                    scaled(peak),
                    scaled(start.distance(suffix.len())),
                    scaled(start.distance(0)),
                    choice as u8,
                    scaled(1. - start.copy(0)),
                    scaled(e.end),
                    path.map_or(0, |p| scaled((-p.cost / f32::from(p.steps)).exp())),
                    path.map_or(0, |p| scaled(p.low)),
                    path.map_or(0, |p| p.source),
                    path.map_or(0, |p| p.matches),
                    path.map_or(0, |p| scaled(p.copy)),
                    e.frequency,
                    scaled(e.share),
                    e.specificity,
                    e.relation as u8,
                    self.knows(&format!("{line}{suffix}")) as u8,
                    (suffix.starts_with('-')) as u8,
                    (first.is_ascii_alphanumeric()) as u8,
                    (suffix.contains('.') || suffix.contains('/')) as u8,
                    line.contains(' ') as u8,
                ];
                f.extend_from_slice(&e.syntax.unwrap_or([0; 29])[8..]);
                f.extend_from_slice(&[
                    e.route,
                    e.prior,
                    e.binding as u8,
                    (e.relation || e.binding) as u8,
                    (e.specificity > 0 && path.is_some()) as u8,
                    (word.contains('_') || word.contains('-')) as u8,
                    e.piece,
                ]);
                Some((suffix, f))
            })
            .collect()
    }

    pub(crate) fn predict(
        &self,
        ctx: &Context,
        line: &str,
        stale: &impl Fn() -> bool,
    ) -> Option<String> {
        let choices = self.choices(ctx, line, stale);
        let mut grounded = choices.iter().filter(|(_, f)| f[BINDING] != 0);
        let unique = grounded.next().filter(|_| grounded.next().is_none());
        if let Some((s, _)) = unique {
            return Some(s.clone());
        }
        choices
            .into_iter()
            .map(|(s, f)| {
                let mut value = forest(UTILITY, &f);
                if f[BASELINE] != 0 {
                    if f[CHAR_STOP] < 180 || f[LENGTH_STOP] < 180 {
                        value = value.max(0);
                    }
                } else if f[SHORTER] != 0 {
                    // Preserve the longer existing completion when both agree.
                    value -= 4000;
                }
                (value, s)
            })
            .max()
            .filter(|(v, _)| *v >= MIN_UTILITY)
            .map(|(_, s)| s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Exercise the network directly, without syntax candidates, history
    // shortcuts, bindings or the utility forest supplying the expected text.
    fn decode(ctx: &Context, line: &str) -> Pool {
        let decoder = Decoder::load();
        let signals = Signals::new(ctx);
        let mut pool = Pool::new();
        decoder.beam(
            &signals,
            line,
            &decoder.next(&signals, line),
            &mut pool,
            &|| false,
        );
        pool
    }

    #[test]
    fn beam_can_cross_spaces_and_copy_an_older_argument() {
        let ctx = Context::from_parts(
            "~/workspace",
            vec![],
            &[
                "git checkout main".into(),
                "git branch feature/mastodon".into(),
            ],
            "",
            "0",
        );
        let candidates = decode(&ctx, "git me");
        let path = candidates["rge feature/mastodon"].path.as_ref().unwrap();
        assert_eq!(path.source, 4);
        assert!(path.steps < path.suffix.len() as u8);
        assert!(!decode(&Context::default(), "git me").contains_key("rge feature/mastodon"));
    }

    #[test]
    fn beam_copies_composed_paths_from_a_directory_listing() {
        let ctx = Context::from_parts(
            "~/workspace",
            vec!["docs/".into()],
            &["ls docs".into()],
            "basics.md\nother.txt",
            "0",
        );
        let candidates = decode(&ctx, "head -n 5 docs/ba");
        assert_eq!(candidates["sics.md"].path.as_ref().unwrap().source, 6);
    }

    #[test]
    fn beam_keeps_competing_multiword_continuations() {
        let ctx = Context::from_parts("~/workspace", vec![], &["git status".into()], "", "0");
        let candidates = decode(&ctx, "git log --");
        assert!(candidates.contains_key("oneline -5"));
        assert!(candidates.len() > 1);
    }
}
