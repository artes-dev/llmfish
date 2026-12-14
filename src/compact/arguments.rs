//! Candidate generation for context-dependent argument positions.
use crate::Context;
const PACKAGES: &str = include_str!("../../model/packages.tsv");

// Never turn untrusted output into a new command, flag, glob or operation.
pub(super) fn plain(s: &str) -> bool {
    (1..=96).contains(&s.len())
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
}

fn package(manager: &str, name: &str) -> Option<&'static str> {
    PACKAGES.lines().find_map(|row| {
        let (source, entry) = row.split_once('\t')?;
        let (alias, package) = entry.split_once('\t')?;
        (source == manager && name == alias).then_some(package)
    })
}

// Allow a single transposition or inserted/deleted byte in the previous command.
pub(super) fn typo(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let common = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    match (&a[common..], &b[common..]) {
        ([x, y, rest @ ..], [u, v, other @ ..]) if x == v && y == u && rest == other => true,
        (first, second) => first.get(1..) == Some(second) || second.get(1..) == Some(first),
    }
}

// Only use known package names, never install arbitrary text from stderr.
// A privileged retry requires the user to have already typed sudo.
pub(super) fn recovery(ctx: &Context, line: &str) -> Option<String> {
    let prev = ctx.history.first()?;
    if line.starts_with("sudo") && prev == "sudo apt update" && !ctx.failed {
        let cmd = ctx.history.get(1)?.split_whitespace().next()?;
        let flag = if line.starts_with("sudo apt install -y") {
            " -y"
        } else {
            ""
        };
        return Some(format!("sudo apt install{flag} {}", package("apt", cmd)?));
    }
    if !ctx.failed {
        return None;
    }
    let output = ctx.output.join("\n");
    let cmd = prev.split_whitespace().next()?;
    if "mkdir ".starts_with(line) || line.starts_with("mkdir ") {
        if let Some(path) = prev.strip_prefix("touch ").filter(|s| plain(s))
            && output.contains("No such file or directory")
            && let Some((parent, _)) = path.rsplit_once('/')
            && plain(parent)
        {
            return Some(format!("mkdir {parent}"));
        }
        if let Some(path) = prev.strip_prefix("cd ").filter(|s| plain(s))
            && output.contains("No such file or directory")
        {
            return Some(format!("mkdir {path}"));
        }
    }
    if line.starts_with("git ")
        && let Some(args) = prev.strip_prefix("git ")
    {
        let (mistake, rest) = args.split_once(' ').unwrap_or((args, ""));
        for sub in [
            "status", "branch", "remote", "commit", "diff", "checkout", "switch", "log", "add",
        ] {
            if typo(mistake, sub) {
                let fixed = format!("git {sub} {rest}");
                if fixed.starts_with(line) {
                    return Some(fixed.trim_end().to_owned());
                }
            }
        }
    }
    if line.starts_with("sudo")
        && !prev.starts_with("sudo ")
        && (output.contains("ermission denied") || output.contains("Are you root"))
        && matches!(cmd, "apt" | "apt-get" | "mkdir" | "touch" | "cp" | "mv")
        && prev
            .split_whitespace()
            .all(|s| plain(s.trim_start_matches('-')))
    {
        return Some(format!("sudo {prev}"));
    }
    if output.contains("command not found") || output.contains("Unknown command") {
        if let Some((_, args)) = prev.split_once(' ')
            && args.split_whitespace().all(plain)
        {
            for correct in [
                "mkdir", "cat", "touch", "python", "python3", "node", "cargo", "docker", "which",
            ] {
                if typo(cmd, correct) {
                    let fixed = format!("{correct} {args}");
                    if fixed.starts_with(line) {
                        return Some(fixed);
                    }
                }
            }
        }
        for base in ["sudo apt install", "apt install", "sudo apt-get install"] {
            if line.starts_with(base.split(' ').next()?)
                && (line.starts_with(base) || base.starts_with(line))
            {
                let flag = if line.contains(" -y") { " -y" } else { "" };
                return Some(format!("{base}{flag} {}", package("apt", cmd)?));
            }
        }
        let (typed, _) = line.split_once(' ')?;
        if plain(typed) && !typed.contains('/') && prev.ends_with(" --version") {
            return Some(format!("{typed} --version"));
        }
    }
    if line.starts_with("pip")
        && let Some((_, rest)) = output.split_once("No module named '")
    {
        let (name, _) = rest.split_once('\'')?;
        return Some(format!("pip install {}", package("pip", name)?));
    }
    None
}

// Bind each slot only when a unique directory entry fits the text already
// typed. No cartesian product or guesses between ambiguous file names.
pub(super) fn bind(pattern: &str, ctx: &Context, line: &str) -> Option<String> {
    let (literal, slots) = pattern.split_once('{')?;
    if !line.starts_with(literal) && !literal.starts_with(line) {
        return None;
    }
    let mut text = literal.to_owned();
    for slot in slots.split('{') {
        let (kind, after) = slot.split_once('}')?;
        let prefix = line.get(text.len()..).unwrap_or_default();
        let typed = prefix.split(' ').next()?;
        let mut matches = ctx.files.iter().filter(|name| {
            !name.starts_with('-')
                && name.ends_with('/') == (kind == "dir")
                && if prefix.contains(' ') {
                    name.trim_end_matches('/') == typed
                } else {
                    name.starts_with(typed)
                }
        });
        let file = matches.next()?;
        if matches.next().is_some() || text.split_whitespace().skip(1).any(|word| word == file) {
            return None;
        }
        text.push_str(file.trim_end_matches('/'));
        text.push_str(after);
    }
    (text.starts_with(line) && text.len() > line.len()).then_some(text)
}

// Reuse arguments only in compatible positions. A screen token can never
// supply a command name. Each row is from the already filtered Context.
pub(super) fn contextual(ctx: &Context, line: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut offer = |text: String| {
        if text.len() > line.len() && text.starts_with(line) {
            result.push(text);
        }
    };
    let prev = ctx.history.first().map_or("", String::as_str);
    let args: Vec<_> = prev.split_whitespace().collect();
    if let Some(&last) = args.last().filter(|s| plain(s)) {
        let name = last.strip_prefix("./").unwrap_or(last);
        if !ctx.failed && args.first() == Some(&"mkdir") {
            offer(format!("cd {last}"));
            // Complete the second argument with the directory just created.
            if let Some((cmd @ ("cp" | "mv"), rest)) = line.split_once(' ')
                && !rest.is_empty()
                && ctx.files.iter().any(|s| s.strip_suffix('/') == Some(last))
            {
                for file in ctx.files.iter().filter(|s| !s.ends_with('/') && plain(s)) {
                    offer(format!("{cmd} {file} {last}/"));
                }
            }
        }
        if !ctx.failed
            && matches!(args.as_slice(), ["python" | "python3", "-m", "venv", _])
            && !last.starts_with('/')
        {
            for cmd in ["source", "."] {
                if line.starts_with(cmd) {
                    offer(format!("{cmd} {last}/bin/activate"));
                }
            }
        }
        if matches!(args.first(), Some(&"touch" | &"tee"))
            || args.contains(&">")
            || args.contains(&">>")
        {
            for cmd in ["cat", "less", "wc -l", "head", "tail"] {
                if line.starts_with(cmd) && ctx.files.iter().any(|s| s == name) {
                    offer(format!("{cmd} {name}"));
                }
            }
        }
        if let ["ls", parent] = args[..]
            && !ctx.failed
            && plain(parent)
            && let Some((cmd, prefix)) = line.split_once(' ')
            && matches!(cmd, "ls" | "cd" | "cat" | "less")
            && prefix.starts_with(parent.trim_end_matches('/'))
            && let Some(output) = ctx.output.last()
        {
            for child in output
                .split_whitespace()
                .filter(|s| plain(s) && !s.starts_with('.'))
            {
                offer(format!("{cmd} {}/{child}", parent.trim_end_matches('/')));
            }
        }
        if matches!(
            args.as_slice(),
            ["git", "switch" | "checkout", ..] | ["git", "branch", _]
        ) && line.starts_with("git push")
        {
            offer(format!("git push -u origin {name}"));
        }
        if !ctx.failed && matches!(args.as_slice(), ["git", "branch", _]) {
            offer(format!("git checkout {name}"));
            offer(format!("git switch {name}"));
        }
        if ctx.failed && prev.starts_with("./") && args.len() == 1 && line.starts_with("chmod ") {
            offer(format!("chmod +x {name}"));
        }
        if ctx.failed && args.first() == Some(&"cd") && line.starts_with("mkdir") {
            offer(format!("mkdir {last}"));
        }
        if line.starts_with("journalctl") && args.contains(&"systemctl") {
            offer(format!("journalctl -u {name}"));
        }
    }
    if line.starts_with("pip ")
        && (ctx.files.iter().any(|s| s == "requirements.txt")
            || prev.ends_with("> requirements.txt"))
    {
        offer("pip install -r requirements.txt".to_owned());
    }
    if let Some(rest) = line.strip_prefix("cp ")
        && let Some((src, dest)) = rest.split_once(' ')
        && !dest.is_empty()
        && plain(src)
        && ctx.files.iter().any(|s| s == src)
        && !ctx
            .files
            .iter()
            .any(|s| s.strip_suffix(".bak") == Some(src))
    {
        offer(format!("cp {src} {src}.bak"));
    }
    if line.starts_with("git ") {
        if line.starts_with("git push") && !ctx.failed {
            for command in ctx.history.iter().take(6) {
                let words: Vec<_> = command.split_whitespace().collect();
                if let ["git", "switch" | "checkout", .., branch] = words.as_slice() {
                    if plain(branch) && *branch != "main" && *branch != "master" {
                        let flag = if line.starts_with("git push --") {
                            "--set-upstream"
                        } else {
                            "-u"
                        };
                        offer(format!("git push {flag} origin {branch}"));
                    }
                    break;
                }
            }
        }
        if line.starts_with("git add ")
            && let Some(files) = prev.strip_prefix("touch ")
            && files
                .split_whitespace()
                .all(|s| plain(s) && ctx.files.iter().any(|f| f == s))
        {
            offer(format!("git add {files}"));
        }
        for row in &ctx.output {
            if line.starts_with("git push")
                && let Some(branch) = row.strip_prefix("On branch ").filter(|s| plain(s))
            {
                offer(format!("git push -u origin {branch}"));
            }
            if let Some(path) = row
                .strip_prefix("modified:")
                .map(str::trim)
                .filter(|s| plain(s))
            {
                offer(format!("git add {path}"));
            }
        }
    }
    if !ctx.failed && matches!(prev, "kubectl get pods" | "docker ps" | "sudo docker ps") {
        let docker = prev.ends_with("docker ps");
        let commands: &[&str] = if docker {
            if line.starts_with("sudo docker") {
                &["sudo docker logs", "sudo docker inspect"]
            } else {
                &["docker logs", "docker inspect"]
            }
        } else {
            &["kubectl describe pod", "kubectl logs", "kubectl exec -it"]
        };
        for row in &ctx.output {
            let mut columns = row.split_whitespace();
            let name = if docker {
                columns.next_back()
            } else {
                columns.next()
            };
            if let Some(name) = name
                && !matches!(name, "NAME" | "NAMES")
                && plain(name)
                && columns.next().is_some()
            {
                for command in commands {
                    if line.starts_with(command)
                        || (line.starts_with("sudo docker l") && command.starts_with(line))
                    {
                        offer(format!("{command} {name}"));
                    }
                }
            }
        }
    }
    if line.starts_with("tar ") || line.starts_with("unzip") {
        for file in ctx.files.iter().filter(|s| !s.starts_with('-')) {
            if let Some(dir) = file.strip_suffix('/') {
                if let Some((_, flags)) = line.split_once(' ')
                    && !ctx
                        .files
                        .iter()
                        .any(|s| s.strip_suffix(".tar.gz") == Some(dir))
                {
                    let flags = flags.split(' ').next().unwrap_or_default();
                    if matches!(flags, "czf" | "-czf" | "-czvf") {
                        offer(format!("tar {flags} {dir}.tar.gz {dir}"));
                    }
                }
            } else if file.ends_with(".tar.gz") || file.ends_with(".tgz") {
                for flags in ["xzf", "-xzf", "-xzvf", "tzf", "-tzf"] {
                    if line.starts_with(&format!("tar {flags}")) {
                        offer(format!("tar {flags} {file}"));
                    }
                }
            } else if file.ends_with(".zip") {
                offer(format!("unzip {file}"));
            }
        }
    }
    result
}
