//! Shared contextual input and copy slots for training and inference.
use super::{arguments::plain, head};
use crate::Context;

pub(super) const INPUTS: usize = 32;
pub(super) const SOURCES: usize = 6;

pub(super) struct Signals {
    base: [u16; INPUTS],
    pub slots: [Vec<String>; SOURCES],
}

fn key(s: &str) -> u16 {
    (s.as_bytes()
        .iter()
        .fold(0u16, |h, &c| h.wrapping_mul(131).wrapping_add(c.into()))
        & 0x3fff)
        + 96
}

pub(super) fn length(n: usize) -> usize {
    match n {
        0 => 0,
        1 => 1,
        2..=3 => 2,
        4..=6 => 3,
        7..=10 => 4,
        11..=16 => 5,
        17..=24 => 6,
        _ => 7,
    }
}

fn add(slots: &mut Vec<String>, name: &str) {
    if slots.len() < 16
        && plain(name)
        && !name.starts_with('.')
        && !name.contains("/.")
        && !slots.iter().any(|s| s == name)
    {
        slots.push(name.to_owned());
    }
}

impl Signals {
    pub fn new(ctx: &Context) -> Self {
        let mut slots: [Vec<String>; SOURCES] = Default::default();
        for file in &ctx.files {
            add(
                &mut slots[usize::from(file.ends_with('/'))],
                file.trim_end_matches('/'),
            );
        }
        for (i, cmd) in ctx.history.iter().take(6).enumerate() {
            for word in cmd.split_whitespace().skip(1) {
                add(&mut slots[if i == 0 { 2 } else { 3 }], word);
            }
        }
        for line in ctx.output.iter().rev() {
            for word in line.split_whitespace().rev() {
                add(&mut slots[4], word.trim_matches(['\'', '"', ',', ':']));
            }
        }
        add(&mut slots[5], &ctx.directory);
        if let Some(parent) = ctx
            .history
            .first()
            .and_then(|s| s.strip_prefix("ls "))
            .filter(|s| plain(s))
            && !ctx.failed
        {
            let (left, right) = slots.split_at_mut(5);
            for item in &left[4] {
                if !item.contains('/') {
                    add(
                        &mut right[0],
                        &format!("{}/{item}", parent.trim_end_matches('/')),
                    );
                }
            }
        }
        let mut base = [0; INPUTS];
        for (i, cmd) in ctx.history.iter().take(3).enumerate() {
            base[18 + i] = key(head(cmd));
        }
        base[21] = key(&ctx.directory);
        base[22] = if ctx.failed { 1 } else { 2 };
        base[23] = ctx.files.iter().take(16).fold(0u16, |h, name| {
            let kind = if name.ends_with('/') {
                "/"
            } else {
                name.rsplit('.').next().unwrap_or(name)
            };
            h.wrapping_add(key(kind))
        }) % 16384
            + 96;
        base[24] = ctx
            .output
            .first()
            .map_or(0, |s| key(s.split_whitespace().next().unwrap_or("")));
        base[25] = ctx
            .files
            .iter()
            .find(|s| {
                matches!(
                    s.as_str(),
                    "Cargo.toml"
                        | "package.json"
                        | "pyproject.toml"
                        | "go.mod"
                        | "Makefile"
                        | "requirements.txt"
                        | "Dockerfile"
                        | "CMakeLists.txt"
                )
            })
            .map_or(0, |s| key(s));
        Self { base, slots }
    }

    pub fn encode(&self, line: &str) -> [u16; INPUTS] {
        let mut v = self.base;
        for (out, b) in v[..16].iter_mut().rev().zip(line.bytes().rev()) {
            *out = if matches!(b, b' '..=b'~') {
                (b - 31).into()
            } else {
                0
            };
        }
        v[16] = key(line.split(' ').next().unwrap_or_default());
        let (before, word) = line.rsplit_once(' ').unwrap_or(("", line));
        v[17] = key(before.rsplit(' ').next().unwrap_or_default());
        if !before.is_empty() && !word.starts_with('-') {
            for (i, slot) in self.slots.iter().enumerate() {
                let mut matches = 0;
                for name in slot {
                    if name == word {
                        matches = 4;
                        break;
                    }
                    if name.starts_with(word) {
                        matches = (matches + 1).min(3);
                    }
                }
                v[26 + i] = matches;
            }
        }
        v
    }

    fn source(&self, line: &str, suffix: &str) -> u16 {
        if suffix.is_empty() {
            return 0;
        }
        if let Some((_, word)) = line.rsplit_once(' ') {
            let rest = suffix.split(' ').next().unwrap_or_default();
            if !rest.is_empty() {
                for (i, slot) in self.slots.iter().enumerate() {
                    if slot
                        .iter()
                        .any(|name| name.strip_prefix(word) == Some(rest))
                    {
                        return (i + 1) as u16;
                    }
                }
            }
        }
        0
    }
}

/// Training examples are packed little endian, one row per proper prefix plus stop.
pub fn training_vectors(
    ctx: &Context,
    cmd: &str,
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    if !cmd.bytes().all(|b| matches!(b, b' '..=b'~')) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "expected printable ASCII",
        ));
    }
    let signals = Signals::new(ctx);
    for i in 2..=cmd.len() {
        let (line, suffix) = cmd.split_at(i);
        let mut row = [0u16; INPUTS + 3];
        row[..INPUTS].copy_from_slice(&signals.encode(line));
        row[INPUTS] = suffix.as_bytes().first().map_or(0, |c| (c - 31).into());
        row[INPUTS + 1] = length(suffix.len()) as u16;
        row[INPUTS + 2] = signals.source(line, suffix);
        let mut buf = [0u8; (INPUTS + 3) * 2];
        for (dst, w) in buf.as_chunks_mut::<2>().0.iter_mut().zip(row) {
            *dst = w.to_le_bytes();
        }
        out.write_all(&buf)?;
    }
    Ok(())
}
