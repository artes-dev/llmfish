//! Use the compact decoder to decide when to ask the GGUF and when to stop.
//! These thresholds apply only after a compact miss, never to v5 on its own.
use crate::{Context, compact};

pub(crate) struct Fallback<'a> {
    model: &'a compact::Model,
    ctx: &'a Context,
    line: &'a str,
    next: [f32; 96],
    related: bool,
    has_context: bool,
    in_word: bool,
}

impl<'a> Fallback<'a> {
    pub(crate) fn new(model: &'a compact::Model, ctx: &'a Context, line: &'a str) -> Option<Self> {
        let command = line.split(' ').next()?;
        let word = line.rsplit(' ').next()?;
        let (next, zero_length) = model.forecast(ctx, line);
        let has_context =
            !ctx.files.is_empty() || !ctx.history.is_empty() || !ctx.output.is_empty();
        // The character and remaining-length heads can both predict stop.
        // With context, also require a known endpoint. A directory can have
        // children and new output can extend a previously complete command.
        let endpoint = (!word.ends_with('/') && ctx.files.iter().any(|s| s == word))
            || (ctx.output.is_empty() && ctx.history.iter().any(|s| s == line));
        if next[0] >= 0.35 && (!has_context || zero_length >= 0.35 && endpoint) {
            return None;
        }
        let related = ctx.failed
            || compact::project(command, ctx)
            || ctx
                .history
                .iter()
                .take(6)
                .any(|h| h.split(' ').next() == Some(command))
            || !word.is_empty()
                && (ctx.files.iter().any(|f| f.starts_with(word))
                    || ctx
                        .output
                        .iter()
                        .flat_map(|s| s.split_whitespace())
                        .any(|s| s.starts_with(word)));
        let in_word = word.len() >= 2 && line.contains(' ') && !word.starts_with('-');
        Some(Self {
            model,
            ctx,
            line,
            next,
            related,
            has_context,
            in_word,
        })
    }

    fn support(next: &[f32; 96], piece: &[u8]) -> f32 {
        // Class zero is stop. Printable ASCII occupies classes 1 through 95.
        match piece.first() {
            Some(&c @ b' '..=b'~') => next[usize::from(c - 31)],
            _ => 0.,
        }
    }

    pub(crate) fn accept(&self, piece: &[u8], probability: f32, generated: &[u8]) -> bool {
        if generated.is_empty() {
            // Agreement on a leading space alone says little about which
            // argument follows it. Only relax the token floor inside a word.
            let support = Self::support(&self.next, piece);
            let spelling = self.in_word && piece.first().is_some_and(u8::is_ascii_alphanumeric);
            let confident = if self.has_context { 0.75 } else { 0.90 };
            return probability >= confident
                || probability >= 0.35 && (self.related || support >= 0.15 || spelling)
                || probability >= 0.10 && support >= 0.50 && !piece.starts_with(b" ");
        }
        if self.related {
            return probability >= 0.35;
        }
        // Without related context, require stronger evidence to cross a
        // word boundary. Keep the useful prefix if the next token fails.
        if piece.contains(&b' ') {
            return probability >= if self.has_context { 0.90 } else { 0.97 };
        }
        if probability >= 0.75 {
            return true;
        }
        if probability < 0.15 {
            return false;
        }
        let Ok(suffix) = std::str::from_utf8(generated) else {
            return false;
        };
        let (next, _) = self
            .model
            .forecast(self.ctx, &format!("{}{suffix}", self.line));
        Self::support(&next, piece) >= 0.50
    }

    pub(crate) fn alternative(&self, piece: &[u8]) -> bool {
        !piece.starts_with(b" ") && Self::support(&self.next, piece) >= 0.65
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_file_can_skip_prefill_but_a_directory_can_continue() {
        let model = compact::Model::load();
        let ctx = Context::from_parts(
            "~/work",
            vec!["log.txt".into(), "src/".into()],
            &[],
            "",
            "0",
        );
        assert!(Fallback::new(&model, &ctx, "cat log.txt").is_none());
        assert!(Fallback::new(&model, &ctx, "cat src/").is_some());
    }

    #[test]
    fn a_supported_letter_can_rescue_a_token_but_a_space_cannot() {
        let model = compact::Model::load();
        let ctx = Context::default();
        let mut policy = Fallback::new(&model, &ctx, "podman ").unwrap();
        policy.next.fill(0.);
        assert!(!policy.accept(b"ps", 0.40, b""));
        policy.next[(b'p' - 31) as usize] = 0.80;
        assert!(policy.accept(b"ps", 0.20, b""));
        assert!(policy.alternative(b"ps"));
        assert!(!policy.alternative(b"images"));
        policy.next[1] = 0.95;
        assert!(!policy.accept(b" -a", 0.20, b""));
        assert!(!policy.alternative(b" -a"));
        assert!(!policy.alternative(&[0xff]));
        assert!(!policy.alternative(&[]));
    }

    #[test]
    fn speculative_arguments_need_related_context() {
        let model = compact::Model::load();
        let ctx = |history: &str| {
            Context::from_parts("~/work", vec!["src/".into()], &[history.into()], "", "0")
        };
        let unrelated = ctx("ls");
        let policy = Fallback::new(&model, &unrelated, "podman ").unwrap();
        assert!(!policy.accept(b" -a", 0.50, b"ps"));
        assert!(policy.accept(b" -a", 0.99, b"ps"));
        let related = ctx("podman images");
        let policy = Fallback::new(&model, &related, "podman ").unwrap();
        assert!(policy.accept(b" -a", 0.50, b"ps"));
        assert!(!policy.accept(b" -a", 0.20, b"ps"));
    }
}
