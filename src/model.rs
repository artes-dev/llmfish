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
        })
    }
}

pub struct Session<'a> {
    ctx: LlamaContext<'a>,
    vocab: LlamaVocab<'a>,
    batch: LlamaBatch<'a>,
    cached: Vec<LlamaToken>,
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

    pub fn generate(&mut self, prompt: &str, stale: impl Fn() -> bool) -> Result<String> {
        self.prefill(prompt)?;
        let mut bytes = Vec::new();
        for _ in 0..24 {
            if stale() {
                return Ok(String::new());
            }
            let logits = self.ctx.get_logits();
            let (index, &best) = logits
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap();
            let token = LlamaToken(index as i32);
            if self.vocab.is_eog(token) || self.vocab.is_control(token) {
                break;
            }
            // Keep deterministic, sufficiently likely continuations only.
            let mass: f32 = logits.iter().map(|l| (l - best).exp()).sum();
            if mass.recip() < 0.35 {
                break;
            }
            let piece = self.vocab.token_to_piece(token, false, None);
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
