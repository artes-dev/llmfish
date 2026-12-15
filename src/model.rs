use crate::fallback::Fallback;
use anyhow::{Result, ensure};
use llama_cpp_2::{
    context::{LlamaContext, params::LlamaContextParams},
    llama_backend::LlamaBackend,
    llama_batch::LlamaBatch,
    model::{LlamaModel, params::LlamaModelParams},
    token::LlamaToken,
    vocab::LlamaVocab,
};
use std::{path::Path, thread};

pub struct Model {
    weights: LlamaModel,
    backend: LlamaBackend,
}

impl Model {
    pub fn load(path: &Path) -> Result<Self> {
        let mut backend = LlamaBackend::init()?;
        backend.void_logs();
        let weights = LlamaModel::load_from_file(&backend, path, &LlamaModelParams::default())?;
        Ok(Self { weights, backend })
    }

    pub fn session(&self) -> Result<Session<'_>> {
        let cores = thread::available_parallelism().map_or(2, |n| n.get() as i32);
        let params = LlamaContextParams::default()
            .with_n_ctx(1024.try_into().ok())
            .with_n_batch(1024)
            .with_n_threads(cores.min(4))
            .with_n_threads_batch(cores.min(8));
        Ok(Session {
            ctx: self.weights.new_context(&self.backend, params)?,
            vocab: self.weights.vocab(),
            batch: LlamaBatch::new(1024, 1),
            cached: vec![],
            initial: vec![],
            pieces: vec![],
        })
    }
}

pub struct Session<'a> {
    ctx: LlamaContext<'a>,
    vocab: LlamaVocab<'a>,
    batch: LlamaBatch<'a>,
    cached: Vec<LlamaToken>,
    initial: Vec<u8>,
    pieces: Vec<Vec<u8>>,
}

impl Session<'_> {
    fn append(&mut self, tokens: &[LlamaToken]) -> Result<()> {
        self.batch.clear();
        for (i, &token) in tokens.iter().enumerate() {
            self.batch.add(
                token,
                (self.cached.len() + i) as i32,
                &[0],
                i + 1 == tokens.len(),
            )?;
        }
        if let Err(e) = self.ctx.decode(&mut self.batch) {
            self.ctx.clear_kv_cache();
            self.cached.clear();
            return Err(e.into());
        }
        self.cached.extend_from_slice(tokens);
        Ok(())
    }

    // Re-tokenize the prefix because typing one letter may merge the last tokens.
    // Only decode the part that changed, including one token to refresh logits.
    pub fn prefill(&mut self, prompt: &str) -> Result<()> {
        let input = self.vocab.tokenize(prompt.as_bytes(), false, true);
        ensure!(
            (1..=996).contains(&input.len()),
            "prompt outside context window"
        );
        let mut keep = input
            .iter()
            .zip(&self.cached)
            .take_while(|(a, b)| a == b)
            .count()
            .min(input.len() - 1);
        if keep < self.cached.len()
            && !self
                .ctx
                .clear_kv_cache_seq(Some(0), Some(keep as u32), None)?
        {
            self.ctx.clear_kv_cache();
            keep = 0;
        }
        self.cached.truncate(keep);
        self.append(&input[keep..])
    }

    /// Marginalize the whole v5 token posterior onto the student's alphabet.
    /// Class zero is stop, including non-printable or non-ASCII leading bytes.
    pub fn distribution(&mut self, prompt: &str) -> Result<Vec<f32>> {
        self.prefill(prompt)?;
        if self.initial.is_empty() {
            self.initial = (0..self.vocab.n_tokens())
                .map(|i| {
                    let t = LlamaToken(i);
                    if self.vocab.is_control(t) || self.vocab.is_eog(t) {
                        return 0;
                    }
                    match self.vocab.token_to_piece(t, false, None).first() {
                        Some(&c @ b' '..=b'~') => c - 31,
                        _ => 0,
                    }
                })
                .collect();
        }
        let logits = self.ctx.get_logits();
        ensure!(self.initial.len() == logits.len(), "vocabulary mismatch");
        let best = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let mut weights = vec![0.0f32; 96];
        for (&class, &value) in self.initial.iter().zip(logits) {
            weights[class as usize] += (value - best).exp();
        }
        let mass: f32 = weights.iter().sum();
        ensure!(mass.is_finite() && mass > 0., "invalid v5 posterior");
        for w in &mut weights {
            *w /= mass;
        }
        Ok(weights)
    }

    /// Training only. Teacher force a complete public example in one causal
    /// pass. Each logit row predicts the token AFTER its position. Inside a
    /// piece, condition on the bytes already typed, never the next byte.
    pub fn trace(&mut self, base: &str, line: &str) -> Result<Vec<Vec<u16>>> {
        ensure!(
            line.is_ascii() && !line.is_empty(),
            "expected ASCII command"
        );
        if self.pieces.is_empty() {
            self.pieces = (0..self.vocab.n_tokens())
                .map(|i| {
                    let t = LlamaToken(i);
                    if self.vocab.is_control(t) || self.vocab.is_eog(t) {
                        Vec::new()
                    } else {
                        self.vocab.token_to_piece(t, false, None)
                    }
                })
                .collect();
        }
        let tokens = self.vocab.tokenize(line.as_bytes(), false, false);
        let mut input = self.vocab.tokenize(base.as_bytes(), false, true);
        ensure!(
            !input.is_empty() && input.len() + tokens.len() < 1024,
            "bad prompt length"
        );
        let start = input.len() - 1;
        let keep = input
            .iter()
            .zip(&self.cached)
            .take_while(|(a, b)| a == b)
            .count()
            .min(start);
        if keep < self.cached.len()
            && !self
                .ctx
                .clear_kv_cache_seq(Some(0), Some(keep as u32), None)?
        {
            anyhow::bail!("cannot reuse cached prompt");
        }
        input.extend_from_slice(&tokens);
        self.batch.clear();
        for (i, &t) in input.iter().enumerate().skip(keep) {
            self.batch.add(t, i as i32, &[0], i >= start)?;
        }
        self.ctx.decode(&mut self.batch)?;
        self.cached = input;
        let mut result = Vec::with_capacity(line.len() + 1);
        let mut offset = 0;
        for i in 0..=tokens.len() {
            let piece = tokens
                .get(i)
                .map(|t| self.pieces[t.0 as usize].as_slice())
                .unwrap_or_default();
            ensure!(
                line.as_bytes()[offset..].starts_with(piece),
                "tokenization did not roundtrip"
            );
            let logits = self.ctx.get_logits_ith((start - keep + i) as i32);
            ensure!(logits.len() == self.pieces.len(), "vocabulary mismatch");
            let best = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let mut rows = vec![[0f32; 96]; piece.len().max(1)];
            for (&logit, candidate) in logits.iter().zip(&self.pieces) {
                let weight = (logit - best).exp();
                for (pos, row) in rows.iter_mut().enumerate() {
                    let next = candidate.get(pos).copied();
                    match next {
                        Some(c @ b' '..=b'~') => row[(c - 31) as usize] += weight,
                        _ if pos == 0 => row[0] += weight,
                        _ => break,
                    }
                    if next != piece.get(pos).copied() {
                        break;
                    }
                }
            }
            for row in rows {
                let total: f32 = row.iter().sum();
                ensure!(total.is_finite() && total > 0.0, "empty teacher posterior");
                result.push(row.map(|v| (v / total * 65535.).round() as u16).to_vec());
            }
            offset += piece.len();
        }
        ensure!(result.len() == line.len() + 1, "misaligned labels");
        Ok(result)
    }

    fn next_token(
        &self,
        fallback: Option<&Fallback<'_>>,
        generated: &[u8],
    ) -> Option<(LlamaToken, Vec<u8>)> {
        let logits = self.ctx.get_logits();
        let (index, &best) = logits
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))?;
        let token = LlamaToken(index as i32);
        if self.vocab.is_eog(token) || self.vocab.is_control(token) {
            return None;
        }
        let mass: f32 = logits.iter().map(|l| (l - best).exp()).sum();
        let probability = mass.recip();
        let piece = self.vocab.token_to_piece(token, false, None);
        let Some(policy) = fallback else {
            return (probability >= 0.35).then_some((token, piece));
        };
        if policy.accept(&piece, probability, generated) {
            return Some((token, piece));
        }
        // Only reconsider the first token. Reuse the same logits, never
        // run another GGUF pass or branch into multiple decode paths.
        const MIN_ALTERNATIVE: f32 = 0.08;
        if !generated.is_empty() || probability < MIN_ALTERNATIVE {
            return None;
        }
        let floor = best + (MIN_ALTERNATIVE * mass).ln();
        logits
            .iter()
            .enumerate()
            .filter(|&(i, &score)| i != index && score >= floor)
            .filter_map(|(i, &score)| {
                let t = LlamaToken(i as i32);
                if self.vocab.is_control(t) || self.vocab.is_eog(t) {
                    return None;
                }
                let text = self.vocab.token_to_piece(t, false, None);
                policy.alternative(&text).then_some((score, t, text))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, t, text)| (t, text))
    }

    pub fn generate(
        &mut self,
        prompt: &str,
        stale: impl Fn() -> bool,
        fallback: Option<&Fallback<'_>>,
    ) -> Result<String> {
        self.prefill(prompt)?;
        let mut bytes = Vec::new();
        for _ in 0..24 {
            if stale() {
                return Ok(String::new());
            }
            let Some((token, piece)) = self.next_token(fallback, &bytes) else {
                break;
            };
            if piece.is_empty() || piece.iter().any(u8::is_ascii_control) {
                break;
            }
            bytes.extend(piece);
            self.append(&[token])?;
        }
        Ok(String::from_utf8(bytes)
            .unwrap_or_default()
            .trim_end()
            .to_owned())
    }
}
