//! The interactive worker and offline replay use the same prediction path.
pub mod compact;
pub mod context;
#[cfg(feature = "terllm")]
mod fallback;
#[cfg(feature = "terllm")]
mod model;
pub mod profile;
pub mod sources;

use anyhow::Result;
pub use context::Context;
use context::{eligible, safe_suffix};
use std::path::PathBuf;

pub enum Backend {
    Compact,
    Gguf(PathBuf),
    Fallback(PathBuf),
}

pub struct Engine {
    pub compact: Option<compact::Model>,
    #[cfg(feature = "terllm")]
    gguf: Option<model::Model>,
}

pub struct Session<'a> {
    compact: Option<&'a compact::Model>,
    #[cfg(feature = "terllm")]
    gguf: Option<model::Session<'a>>,
}

impl Engine {
    pub fn load(backend: Backend) -> Result<Self> {
        #[cfg(not(feature = "terllm"))]
        anyhow::ensure!(
            matches!(backend, Backend::Compact),
            "GGUF support requires the default build. Run ./setup.sh"
        );
        Ok(Self {
            compact: (!matches!(backend, Backend::Gguf(_))).then(compact::Model::load),
            #[cfg(feature = "terllm")]
            gguf: match backend {
                Backend::Compact => None,
                Backend::Gguf(path) | Backend::Fallback(path) => Some(model::Model::load(&path)?),
            },
        })
    }

    pub fn session(&self) -> Result<Session<'_>> {
        Ok(Session {
            compact: self.compact.as_ref(),
            #[cfg(feature = "terllm")]
            gguf: self.gguf.as_ref().map(model::Model::session).transpose()?,
        })
    }
}

impl Session<'_> {
    pub fn warm(&mut self, _ctx: &Context) {
        // In fallback mode, skip all neural decoding until a miss. A big
        // prefill mustn't hold up the first compact prediction on a new line.
        #[cfg(feature = "terllm")]
        if self.compact.is_none()
            && let Some(s) = &mut self.gguf
        {
            let _ = s.prefill(&_ctx.base);
        }
    }

    /// Training only. Get the GGUF prediction without either history shortcut.
    /// Decode failures must not be recorded as intentional abstentions.
    #[cfg(feature = "terllm")]
    pub fn teacher(&mut self, ctx: &Context, line: &str) -> Result<String> {
        anyhow::ensure!(eligible(line), "invalid training prefix");
        let model = self
            .gguf
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("missing teacher"))?;
        let suffix = model.generate(&ctx.prompt(line), || false, None)?;
        Ok(if safe_suffix(line, &suffix) {
            suffix
        } else {
            String::new()
        })
    }

    #[cfg(feature = "terllm")]
    pub fn teacher_distribution(&mut self, ctx: &Context, line: &str) -> Result<Vec<f32>> {
        anyhow::ensure!(eligible(line), "invalid training prefix");
        self.gguf
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("missing teacher"))?
            .distribution(&ctx.prompt(line))
    }

    #[cfg(feature = "terllm")]
    pub fn trace(&mut self, ctx: &Context, command: &str) -> Result<Vec<Vec<u16>>> {
        anyhow::ensure!(eligible(command), "invalid training command");
        self.gguf
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("missing teacher"))?
            .trace(&format!("{}<|cmd|>", ctx.base), command)
    }

    pub fn predict(
        &mut self,
        ctx: &Context,
        line: &str,
        stale: impl Fn() -> bool,
    ) -> Option<String> {
        self.predict_with_fallback_gate(ctx, line, stale, || true)
    }

    /// The interactive worker can cancel a transient miss before starting
    /// GGUF inference. Direct replay has no stream of overlapping edits.
    pub fn predict_with_fallback_gate(
        &mut self,
        ctx: &Context,
        line: &str,
        stale: impl Fn() -> bool,
        _allow_fallback: impl FnOnce() -> bool,
    ) -> Option<String> {
        if !eligible(line) || stale() {
            return None;
        }
        let mut hits = ctx
            .matches(line)
            .map(|h| &h[line.len()..])
            .filter(|s| safe_suffix(line, s));
        let first = hits.next();
        // Preserve the plugin's fast path for long, unambiguous history hits.
        if let Some(hit) = first
            && line.len() >= 8
            && hits.next().is_none()
        {
            return (!stale()).then(|| hit.to_owned());
        }
        if self.compact.is_some()
            && let Some(suffix) = ctx.sources.predict(ctx, line)
        {
            return (!stale()).then_some(suffix);
        }
        if let Some(suffix) = self.compact.and_then(|m| m.predict(ctx, line, &stale))
            && safe_suffix(line, &suffix)
        {
            return (!stale()).then_some(suffix);
        }
        #[cfg(feature = "terllm")]
        if let Some(s) = &mut self.gguf
            && !stale()
        {
            let policy = if let Some(model) = self.compact {
                let Some(policy) = fallback::Fallback::new(model, ctx, line) else {
                    return first.filter(|_| !stale()).map(str::to_owned);
                };
                if !_allow_fallback() || stale() {
                    return None;
                }
                Some(policy)
            } else {
                None
            };
            let generated = s
                .generate(&ctx.prompt(line), &stale, policy.as_ref())
                .unwrap_or_default();
            if !stale() {
                return if safe_suffix(line, &generated) {
                    Some(generated)
                } else {
                    first.map(str::to_owned)
                };
            }
        }
        None
    }
}
