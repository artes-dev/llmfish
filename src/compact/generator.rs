//! Small character language model. Dequantize once, outside the editing loop.
use crate::Context;

const WEIGHTS: &[u8] = include_bytes!("../../model/generator.bin");
const CLASSES: usize = 96;
const WINDOW: usize = 16;

fn number(bytes: &mut &[u8]) -> f32 {
    let (v, rest) = bytes.split_at(4);
    *bytes = rest;
    f32::from_le_bytes(v.try_into().unwrap())
}

pub(super) fn matrix(bytes: &mut &[u8], len: usize) -> Vec<f32> {
    let scale = number(bytes);
    let (values, rest) = bytes.split_at(len);
    *bytes = rest;
    values.iter().map(|&b| scale * f32::from(b as i8)).collect()
}

pub(super) struct Dense<const IN: usize, const OUT: usize> {
    weights: Vec<f32>,
    bias: [f32; OUT],
}

impl<const IN: usize, const OUT: usize> Dense<IN, OUT> {
    pub(super) fn read(bytes: &mut &[u8]) -> Self {
        Self {
            weights: matrix(bytes, IN * OUT),
            bias: std::array::from_fn(|_| number(bytes)),
        }
    }

    pub(super) fn forward(&self, input: &[f32; IN], relu: bool) -> [f32; OUT] {
        let mut out = self.bias;
        for (row, &x) in self.weights.as_chunks::<OUT>().0.iter().zip(input) {
            if x != 0.0 {
                for (y, &w) in out.iter_mut().zip(row) {
                    *y += x * w;
                }
            }
        }
        if relu {
            for v in &mut out {
                *v = v.max(0.);
            }
        }
        out
    }
}

fn bucket(s: &[u8]) -> usize {
    s.iter().fold(0, |h, &b| (h * 131 + b as usize) & 4095)
}

pub(super) struct Generator {
    chars: Vec<f32>,
    context: [Vec<f32>; 4],
    first: Dense<256, 256>,
    second: Dense<256, 128>,
    last: Dense<128, CLASSES>,
}

impl Generator {
    pub fn load() -> Self {
        let mut data = WEIGHTS.strip_prefix(b"LFG1").expect("bad character model");
        let model = Self {
            chars: matrix(&mut data, CLASSES * 12),
            context: std::array::from_fn(|_| matrix(&mut data, 4096 * 16)),
            first: Dense::read(&mut data),
            second: Dense::read(&mut data),
            last: Dense::read(&mut data),
        };
        assert!(data.is_empty());
        model
    }

    fn logits(&self, line: &str, prev: usize) -> [f32; CLASSES] {
        let mut input = [0f32; 256];
        for (i, slot) in input[..192].as_chunks_mut::<12>().0.iter_mut().enumerate() {
            let ch = (line.len() + i)
                .checked_sub(WINDOW)
                .map_or(0, |j| line.as_bytes()[j] as usize - 31);
            slot.copy_from_slice(&self.chars[ch * 12..ch * 12 + 12]);
        }
        let (before, word) = line.rsplit_once(' ').unwrap_or(("", line));
        let keys = [
            bucket(line.split(' ').next().unwrap_or_default().as_bytes()),
            prev,
            bucket(&word.as_bytes()[..word.len().min(4)]),
            bucket(before.rsplit(' ').next().unwrap_or_default().as_bytes()),
        ];
        for ((slot, table), k) in input[192..]
            .as_chunks_mut::<16>()
            .0
            .iter_mut()
            .zip(&self.context)
            .zip(keys)
        {
            slot.copy_from_slice(&table[k * 16..k * 16 + 16]);
        }
        let hidden = self.first.forward(&input, true);
        let hidden = self.second.forward(&hidden, true);
        self.last.forward(&hidden, false)
    }

    pub fn generate(
        &self,
        ctx: &Context,
        line: &str,
        threshold: f32,
        stale: &impl Fn() -> bool,
    ) -> Option<String> {
        if !line.bytes().all(|b| matches!(b, b' '..=b'~')) {
            return None;
        }
        let mut previous = if ctx.failed {
            "!".to_owned()
        } else {
            String::new()
        };
        if let Some(cmd) = ctx.history.first() {
            previous.push_str(&cmd.split_whitespace().take(2).collect::<Vec<_>>().join(" "));
        }
        let prev = bucket(previous.as_bytes());
        let mut text = line.to_owned();
        let mut cost = 0.;
        for _ in 0..32 {
            if stale() {
                return None;
            }
            let logits = self.logits(&text, prev);
            let (index, &best) = logits
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))?;
            if index == 0 {
                break;
            }
            let mass: f32 = logits.iter().map(|x| (x - best).exp()).sum();
            let c = (index as u8 + 31) as char;
            let p = mass.recip();
            // Stop at an uncertain boundary rather than extending a good prefix into a guess.
            cost += mass.ln();
            if p < threshold
                || cost > 1.9
                || (c.is_ascii_digit() && !text.ends_with(|b: char| b.is_ascii_digit()))
                || (matches!(c, '_' | '-' | '.') && !text.ends_with(' '))
                || (c == ' ' && (p < 0.73 || text.ends_with(' ')))
                || !(c.is_ascii_alphanumeric() || " ._-+/".contains(c))
            {
                break;
            }
            text.push(c);
        }
        let suffix = text[line.len()..].trim_end();
        if suffix.is_empty()
            || suffix.contains(" -")
            || (line.ends_with(' ') && suffix.starts_with('-'))
        {
            return None;
        }
        Some(suffix.to_owned())
    }
}
