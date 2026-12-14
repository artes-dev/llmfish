use std::{fmt::Write, path::Path};

#[derive(Clone, Default)]
pub struct Context {
    pub base: String,
    pub sources: crate::sources::Sources,
    pub(crate) history: Vec<String>,
    pub(crate) files: Vec<String>,
    pub(crate) output: Vec<String>,
    pub(crate) failed: bool,
    pub(crate) directory: String,
}

fn sensitive(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "api-key",
        "apikey",
        "authorization",
        "bearer ",
        "private key",
        "sk-",
        "ghp_",
        "github_pat_",
        "akia",
        "://",
    ]
    .iter()
    .any(|k| lower.contains(k))
}

pub(crate) fn clean(s: &str) -> bool {
    !s.contains("<|") && !s.chars().any(char::is_control) && !sensitive(s)
}

pub fn valid_directory(cwd: &str) -> bool {
    Path::new(cwd).is_absolute() && cwd.len() <= 192 && clean(cwd)
}

pub fn eligible(s: &str) -> bool {
    (2..=240).contains(&s.len()) && !s.starts_with(char::is_whitespace) && clean(s)
}

// Never render invisible text, terminal escapes or new shell operations.
// The exact displayed suffix is the only text acceptance can insert.
pub fn safe_suffix(line: &str, suffix: &str) -> bool {
    !line.trim_end().ends_with([';', '|', '&', '>', '<'])
        && !suffix.trim().is_empty()
        && suffix.len() <= 160
        && suffix.bytes().all(|b| matches!(b, b' '..=b'~'))
        && !suffix.contains([';', '|', '&', '>', '<', '(', ')', '$', '`', '\\', '#'])
        && clean(&format!("{line}{suffix}"))
}

impl Context {
    pub fn new(cwd: &str, history: &[String], screen: &str, status: &str) -> Self {
        let cwd = if valid_directory(cwd) { cwd } else { "." };
        let mut files = Vec::new();
        if Path::new(cwd).is_absolute()
            && let Ok(entries) = std::fs::read_dir(cwd)
        {
            for item in entries.take(128).flatten() {
                let Some(mut name) = item.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if item.file_type().is_ok_and(|t| t.is_dir()) {
                    name.push('/');
                }
                files.push(name);
            }
        }
        let location = std::env::var_os("HOME")
            .and_then(|home| Path::new(cwd).strip_prefix(home).ok())
            .map(|part| Path::new("~").join(part))
            .unwrap_or_else(|| cwd.into());
        Self::from_parts(&location.to_string_lossy(), files, history, screen, status)
    }

    /// Build the same bounded context from a captured directory listing.
    /// Replays must never consult the live filesystem.
    pub fn from_parts(
        cwd: &str,
        mut files: Vec<String>,
        history: &[String],
        screen: &str,
        status: &str,
    ) -> Self {
        files.truncate(128);
        files.retain(|s| {
            let name = s.strip_suffix('/').unwrap_or(s);
            !name.starts_with('.')
                && (1..=64).contains(&name.len())
                && clean(name)
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        });
        files.sort();
        let cwd = if clean(cwd) && cwd.len() <= 192 {
            cwd
        } else {
            "."
        };
        let mut base = format!("<|cwd|>{cwd}<|ls|>");
        let start = base.len();
        for name in files.iter().take(16) {
            if base.len() + name.len() - start > 144 {
                break;
            }
            if base.len() > start {
                base.push(' ');
            }
            base.push_str(name);
        }
        base.push_str("<|git|><|env|>\n<|hist|>");
        let history: Vec<_> = history
            .iter()
            .take(20)
            .filter(|s| !s.is_empty() && s.len() <= 160 && clean(s))
            .cloned()
            .collect();
        let mut recent = vec![];
        let mut remaining = 280;
        for s in history.iter().take(6) {
            if s.len() > remaining {
                break;
            }
            remaining -= s.len();
            recent.push(format!("$ {s}"));
        }
        recent.reverse();
        base.push_str(&recent.join("\n"));
        let failed = status.parse::<u8>().is_ok_and(|s| s != 0);
        if failed && !recent.is_empty() {
            let _ = write!(base, "  # exit {status}");
        }
        let mut output = vec![];
        let mut remaining = 240;
        for row in screen.lines().rev().take(6).map(str::trim) {
            if !row.is_empty() && row.len() <= remaining && clean(row) {
                remaining -= row.len();
                output.push(row);
            }
        }
        if !output.is_empty() {
            output.reverse();
            base.push_str(if failed { "<|err|>" } else { "<|out|>" });
            base.push_str(&output.join("\n"));
        }
        let mut context = Self {
            base,
            sources: Default::default(),
            history,
            files,
            output: output.into_iter().map(String::from).collect(),
            failed,
            directory: cwd.rsplit('/').next().unwrap_or_default().to_owned(),
        };
        context.sources.screen = std::sync::Arc::new(crate::sources::Catalog::screen(&context));
        context
    }

    pub fn matches<'a>(&'a self, line: &'a str) -> impl Iterator<Item = &'a String> {
        self.history
            .iter()
            .filter(move |h| h.starts_with(line) && h.len() > line.len())
    }

    pub fn prompt(&self, line: &str) -> String {
        let mut prompt = self.base.clone();
        for (i, cmd) in self.matches(line).take(2).enumerate() {
            prompt.push_str(if i == 0 { "<|cand|>" } else { "\n" });
            prompt.push_str(cmd);
        }
        if let Some((_, word)) = line.rsplit_once(' ') {
            let mut matches = self
                .files
                .iter()
                .filter(|s| {
                    s.starts_with(word)
                        && *s != word
                        && (!line.starts_with("cd ") || s.ends_with('/'))
                })
                .take(8);
            if !word.is_empty()
                && let Some(first) = matches.next()
            {
                prompt.push_str("<|fs|>");
                prompt.push_str(first);
                for name in matches {
                    prompt.push(' ');
                    prompt.push_str(name);
                }
            }
        }
        prompt.push_str("<|cmd|>");
        prompt.push_str(line);
        prompt
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_context_in_model_order() {
        let history: Vec<_> = (0..30).map(|n| format!("echo {n}")).collect();
        let ctx = Context::new(".", &history, "old\n1\n2\n3\n4\n5\n6", "1");
        let text = ctx.prompt("echo 1");
        assert!(text.contains("<|hist|>$ echo 5\n$ echo 4"));
        assert!(!text.contains("echo 6"));
        assert!(!text.contains("old"));
        assert!(text.ends_with(
            "$ echo 0  # exit 1<|err|>1\n2\n3\n4\n5\n6<|cand|>echo 10\necho 11<|cmd|>echo 1"
        ));
        assert_eq!(ctx.matches("echo 2").count(), 0);
    }

    #[test]
    fn reject_private_input_and_model_delimiters() {
        for line in [
            "",
            "a",
            " git status",
            "echo password=abc",
            "<|cmd|>",
            "foo\nbar",
            "ghp_xxxx",
        ] {
            assert!(!eligible(line));
        }
        let ctx = Context::new(
            ".",
            &["export API_KEY=abc".into(), "ls".into()],
            "secret: xyz\n<|cmd|>evil\nhello",
            "0",
        );
        assert!(ctx.base.ends_with("$ ls<|out|>hello"));
        assert!(!ctx.base.contains("abc"));
    }

    #[test]
    fn suggestions_are_plain_text() {
        assert!(safe_suffix("git st", "atus --short"));
        for text in [
            "",
            " ",
            "\n",
            "\x1b[0m",
            "a\u{202e}b",
            ";echo",
            "|cat",
            "(date)",
            " && true",
            ">foo",
            "$HOME",
        ] {
            assert!(!safe_suffix("echo ", text));
        }
    }

    #[test]
    fn only_bounded_file_names_not_contents() {
        let path = tempfile::tempdir().unwrap();
        std::fs::write(path.path().join("sample.txt"), "body").unwrap();
        std::fs::write(path.path().join(".env"), "XXX").unwrap();
        let ctx = Context::new(path.path().to_str().unwrap(), &[], "", "0");
        let text = ctx.prompt("cat sam");
        assert!(text.ends_with("<|fs|>sample.txt<|cmd|>cat sam"));
        assert!(!text.contains("body") && !text.contains(".env"));
    }
}
