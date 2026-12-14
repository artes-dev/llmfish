//! Additional bindings for the sequence model. Only insert a name when
//! the typed program and the origin of the name imply compatible roles.
use super::{Context, arguments::plain};

const APT: &str = "ack btop build-essential clang cmake curl diffutils emacs file findutils gawk gcc gdb git htop jq less make man-db nano ncdu neovim ninja-build nodejs npm openssh-server patch perl python3 ranger rsync screen sed shellcheck strace tar tmux tree unzip vim wget whois xclip xz-utils zip zsh";

const PIP: &str = "aiohttp boto3 click django fastapi flask httpx jinja2 matplotlib numpy pandas pydantic pytest redis requests rich scipy sqlalchemy tqdm uvicorn";

// A typed subject can supply an ordinary word and its matching quote.
// Never add a quote after an interpolation, an escape or another quote.
fn subject(line: &str) -> Option<String> {
    let message = line.strip_prefix("git commit -m ")?;
    let quote = message.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let text = &message[1..];
    if !text
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b" :_-".contains(&c))
    {
        return None;
    }
    let complete = text.contains(' ');
    let prefix = text.rsplit(' ').next()?;
    if prefix.len() < 2 {
        return None;
    }
    let slot = if complete { "final" } else { "verb" };
    let mut words = include_str!("../../model/subjects.tsv")
        .lines()
        .filter_map(|row| {
            let (key, rest) = row.split_once('\t')?;
            let (word, _) = rest.split_once('\t')?;
            if key != slot {
                return None;
            }
            word.strip_prefix(prefix)
        });
    let tail = words.next()?;
    if words.next().is_some() || tail.is_empty() {
        return None;
    }
    if complete {
        Some(format!("{tail}{quote}"))
    } else {
        Some(tail.to_owned())
    }
}

pub(super) fn proposals(ctx: &Context, line: &str) -> Vec<String> {
    if let Some(tail) = subject(line) {
        return vec![tail];
    }
    let mut out = vec![];
    let mut add = |text: String| {
        if let Some(suffix) = text.strip_prefix(line)
            && !suffix.is_empty()
        {
            out.push(suffix.to_owned());
        }
    };
    let prev = ctx.history.first().map_or("", String::as_str);
    if ctx.failed {
        // Correct a misspelled tool while preserving the typed operands.
        // Do not introduce flags or infer a new program from screen text.
        if let Some((name, args)) = prev.split_once(' ')
            && plain(name)
            && ctx
                .output
                .iter()
                .any(|s| s.contains("command not found") || s.contains("Unknown command"))
            && !args
                .split_whitespace()
                .any(|w| w.starts_with('.') || w.contains("/.") || super::sequence::restricted(w))
            && args
                .split_whitespace()
                .all(|s| plain(s) || s == "--version")
        {
            for tool in [
                "ls", "cat", "head", "tail", "grep", "python", "python3", "node", "cargo",
                "docker", "git", "zip", "unzip", "which",
            ] {
                if name != tool
                    && super::arguments::typo(name, tool)
                    && (line.starts_with(tool) || tool.starts_with(line))
                {
                    add(format!("{tool} {args}"));
                }
            }
        }
        // Only fill a package in an explicitly typed installation command.
        // These are reviewed same-name packages. Never copy an arbitrary
        // executable or module name out of an error message.
        let output = ctx.output.join(" ");
        for base in ["sudo apt install", "apt install", "sudo apt-get install"] {
            if line.starts_with(base.split_once(" install").unwrap().0)
                && output.contains("command not found")
                && let Some(tool) = prev.split_whitespace().next()
                && APT.split_ascii_whitespace().any(|name| name == tool)
            {
                let flag = if line.contains(" -y") { " -y" } else { "" };
                add(format!("{base}{flag} {tool}"));
            }
        }
        if line.starts_with("pip ")
            && let Some((_, rest)) = output.split_once("No module named '")
            && let Some((module, _)) = rest.split_once('\'')
            && PIP.split_ascii_whitespace().any(|name| name == module)
        {
            add(format!("pip install {module}"));
        }
        if line == "git"
            && prev.starts_with("git ")
            && prev.split_whitespace().all(plain)
            && let Some(text) = super::recovery(ctx, "git ")
        {
            add(text)
        }
        return out;
    }
    let Some((cmd, rest)) = line.split_once(' ') else {
        return out;
    };
    let visible = |s: &str| plain(s) && !s.starts_with('.') && !s.contains("/.");
    if matches!(cmd, "mv" | "cp") && !rest.is_empty() {
        let directory = ctx.history.iter().take(3).find_map(|prev| {
            let name = prev.strip_prefix("mkdir ")?.trim_start_matches("-p ");
            (visible(name)
                && ctx
                    .files
                    .iter()
                    .any(|file| file.strip_suffix('/') == Some(name)))
            .then_some(name)
        });
        if let Some(dir) = directory {
            for file in ctx
                .files
                .iter()
                .filter(|file| !file.ends_with('/') && visible(file))
                .take(16)
            {
                add(format!("{cmd} {file} {dir}/"));
            }
        }
    }
    if (prev == "docker ps" || prev == "sudo docker ps" || prev == "kubectl get pods")
        && [
            "docker l",
            "docker i",
            "sudo docker l",
            "sudo docker i",
            "kubectl l",
            "kubectl d",
            "kubectl exec -it ",
        ]
        .iter()
        .any(|p| line.starts_with(p))
    {
        for full in super::contextual(ctx, line) {
            add(full);
        }
    }
    if cmd == "git" {
        if matches!(prev, "git branch" | "git branch -a" | "git branch -r") {
            for row in &ctx.output {
                let branch = row.trim();
                let branch = branch
                    .strip_prefix("remotes/origin/")
                    .or_else(|| branch.strip_prefix("origin/"))
                    .unwrap_or(branch);
                if visible(branch) && !branch.starts_with("remotes/") {
                    for action in ["checkout", "switch", "merge"] {
                        if rest.starts_with(&action[..2]) {
                            add(format!("git {action} {branch}"));
                        }
                    }
                }
            }
        }
        for entry in ctx.history.iter().take(5) {
            if let Some(name) = entry.strip_prefix("git branch ").filter(|s| visible(s))
                && rest.starts_with("me")
            {
                add(format!("git merge {name}"));
                break;
            }
        }
        if rest.starts_with("pu") && !rest.starts_with("push") {
            for text in super::contextual(ctx, "git push") {
                add(text);
            }
        }
    }
    // A directory listing is evidence for children of that directory.
    if matches!(cmd, "less" | "cat" | "head" | "tail" | "wc" | "ls")
        && let Some(parent) = prev.strip_prefix("ls ").filter(|s| visible(s))
    {
        let (base, word) = line.rsplit_once(' ').unwrap();
        for name in ctx
            .output
            .iter()
            .flat_map(|row| row.split_whitespace())
            .filter(|name| visible(name) && !name.contains('/'))
            .take(16)
        {
            let path = format!("{}/{name}", parent.trim_end_matches('/'));
            if word.len() >= 2 && path.starts_with(word) {
                add(format!("{base} {path}"));
            }
        }
    }
    out
}
