use llmfish::{Backend, Context, Engine, context::safe_suffix};
use std::cell::Cell;

fn context(files: &[&str], history: &[&str], screen: &str, status: &str) -> Context {
    Context::from_parts(
        "~/workspace",
        files.iter().map(|s| s.to_string()).collect(),
        &history.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        screen,
        status,
    )
}

fn check(ctx: &Context, pairs: &[(&str, &str)]) {
    let engine = Engine::load(Backend::Compact).unwrap();
    let mut session = engine.session().unwrap();
    session.warm(ctx);
    for &(prefix, expected) in pairs {
        let got = session.predict(ctx, prefix, || false).unwrap_or_default();
        assert_eq!(got, expected, "prefix {prefix:?}");
        assert!(got.is_empty() || safe_suffix(prefix, &got));
    }
}

#[test]
fn offline_commands_and_flags() {
    check(
        &Context::default(),
        &[
            ("git st", "atus"),
            ("git sta", "tus"),
            ("git status", ""),
            ("git staz", ""),
            ("cargo bu", "ild"),
            ("cargo build --r", "elease"),
            ("npm run d", "ev"),
            ("docker comp", "ose"),
            ("git log --o", "neline"),
            ("sudo git sta", "tus"),
            ("no-such-program xyz", ""),
        ],
    );
}

#[test]
fn generates_new_combinations_and_matches_directory_types() {
    let ctx = context(&["docs.zip", "docs/", "report.csv"], &[], "", "0");
    check(
        &ctx,
        &[
            ("cd do", "cs"),
            ("cat rep", "ort.csv"),
            ("mv report.csv do", "cs/"),
        ],
    );
    let ctx = context(&["zinc-project/"], &[], "", "0");
    check(&ctx, &[("tar czf zinc", "-project.tar.gz zinc-project")]);
    let ctx = context(&[], &["git switch -c feature/abc"], "", "0");
    check(&ctx, &[("git push -u or", "igin feature/abc")]);
}

#[test]
fn screen_and_exit_code_are_local_to_each_prompt() {
    let engine = Engine::load(Backend::Compact).unwrap();
    let mut session = engine.session().unwrap();
    let screen = context(&[], &[], "abcdef.md", "0");
    session.warm(&screen);
    assert_eq!(
        session.predict(&screen, "cat abc", || false).as_deref(),
        Some("def.md")
    );
    let empty = Context::default();
    session.warm(&empty);
    assert!(session.predict(&empty, "cat abc", || false).is_none());
    let error = "bash: rg: command not found";
    let failed = context(&[], &["rg --version"], error, "127");
    check(&failed, &[("sudo apt inst", "all ripgrep")]);
    let success = context(&[], &["rg --version"], error, "0");
    assert_ne!(
        session
            .predict(&success, "sudo apt inst", || false)
            .as_deref(),
        Some("all ripgrep")
    );
}

#[test]
fn unsafe_or_private_copies_never_enter_a_suggestion() {
    let ctx = context(
        &[
            ".hidden",
            "te;bad",
            "test|more",
            "te\nxt",
            "-flag",
            "te_seCret",
        ],
        &["echo text; echo bad", "cat test\u{1b}", "cat test$(oops)"],
        "text;echo\ntext|evil\ntext$HOME",
        "0",
    );
    check(
        &ctx,
        &[
            ("cat te", ""),
            ("cat .hi", ""),
            (" echo te", ""),
            ("git password", ""),
            ("echo text;", ""),
        ],
    );
    let ctx = context(&[], &["echo private-project-54"], "", "0");
    check(&ctx, &[("echo private-", "project-54")]);
}

#[test]
fn cancellation_also_guards_the_history_shortcut() {
    let ctx = context(&[], &["echo private-project-54"], "", "0");
    let engine = Engine::load(Backend::Compact).unwrap();
    let mut session = engine.session().unwrap();
    for line in ["git sta", "echo private-"] {
        let checked = Cell::new(false);
        assert!(
            session
                .predict(&ctx, line, || checked.replace(true))
                .is_none()
        );
    }
}

#[test]
fn unicode_input_and_hostile_terminal_rows_are_bounded() {
    let ctx = context(
        &["-rf", ".private", "file.txt", "te;bad", "café", "first/"],
        &[
            "echo café",
            "printf bad|command",
            "ssh host",
            "echo secret=hidden",
        ],
        "file.txt\nevil;more\nfirst/\nfoo$(bad)\ntoken=hidden\nabc\u{202e}def",
        "1",
    );
    let engine = Engine::load(Backend::Compact).unwrap();
    let mut session = engine.session().unwrap();
    for command in [
        "printf", "echo", "cd", "git", "cat", "sudo", "./", "time", "é",
    ] {
        for word in ["", "-", "a", "fi", "te", "café", "非", "✓", "🙂", "&&", "$"] {
            let line = format!("{command} {word}");
            if let Some(s) = session.predict(&ctx, &line, || false) {
                assert!(safe_suffix(&line, &s));
                assert!(!s.contains("hidden") && !s.contains("evil"));
            }
        }
    }
}

#[test]
fn compact_reuses_new_arguments_and_respects_existing_files() {
    let ctx = context(&["trace-lab/"], &["mkdir -p trace-lab/nested"], "", "0");
    check(&ctx, &[("cd trace-lab/", "nested")]);
    let ctx = context(&["sample.txt", "docs/"], &["mkdir docs"], "", "0");
    check(&ctx, &[("mv sample.t", "xt docs/")]);
    let ctx = context(&[], &["python3 -m venv test-venv"], "", "0");
    check(&ctx, &[("source test-v", "env/bin/activate")]);
    let ctx = context(&[], &["git branch feature/sweeps"], "", "0");
    check(&ctx, &[("git checkout feat", "ure/sweeps")]);
    let ctx = context(&["sample.js"], &[], "", "0");
    check(&ctx, &[("cat sample.js", ""), ("cat my_file.tx", "t")]);
}

#[test]
fn generates_beyond_ranked_candidates_and_honors_cancellation() {
    let ctx = Context::default();
    let engine = Engine::load(Backend::Compact).unwrap();
    let compact = engine.compact.as_ref().unwrap();
    let prefix = "git commit -m \"refact";
    for line in [prefix, "head -n 5 n", "cat /e"] {
        assert!(compact.features(&ctx, line).is_empty());
    }
    check(&ctx, &[("head -n 5 n", "otes"), ("cat /e", "tc")]);
    check(
        &ctx,
        &[
            (prefix, "or"),
            ("git switch -c feat", "ure"),
            ("cat /etc/hos", "ts"),
        ],
    );
    let mut session = engine.session().unwrap();
    let count = Cell::new(0);
    assert!(
        session
            .predict(&ctx, prefix, || {
                count.set(count.get() + 1);
                count.get() >= 3
            })
            .is_none()
    );
    assert!(count.get() >= 3);
}

#[test]
fn binds_repeated_arguments_without_replaying_the_old_command() {
    let branch = context(
        &[],
        &["git commit -m build", "git switch -c feature/tests"],
        "",
        "0",
    );
    check(&branch, &[("git push -u ori", "gin feature/tests")]);
    let files = context(&["one.txt", "two.md"], &["touch one.txt two.md"], "", "0");
    check(&files, &[("git add one", ".txt two.md")]);
    let missing = context(
        &[],
        &["touch folder/item.txt"],
        "No such file or directory",
        "1",
    );
    check(&missing, &[("mkdir ", "folder")]);
}

#[test]
fn finishes_grounded_commands_and_relative_paths() {
    let ctx = context(
        &["calculator.md", "shelf/", "LICENSE"],
        &["pwd", "mkdir shelf"],
        "",
        "0",
    );
    check(&ctx, &[("cp cal", "culator.md shelf/")]);
    let ctx = context(&["docs/"], &["ls docs"], "basics.md\nnotes.txt", "0");
    check(
        &ctx,
        &[("head -n 5 docs/ba", "sics.md"), ("cat docs/ba", "sics.md")],
    );
    let ctx = context(
        &[],
        &["git branch -r"],
        "remotes/origin/data-pipeline\nremotes/origin/main",
        "0",
    );
    check(&ctx, &[("git switch da", "ta-pipeline")]);
    let ctx = context(
        &[],
        &["git checkout main", "git branch feature/ribbon"],
        "",
        "0",
    );
    check(&ctx, &[("git me", "rge feature/ribbon")]);
    check(&Context::default(), &[("git commit -m \"fix uplo", "ad\"")]);
}

#[test]
fn corrections_use_the_previous_command_and_ignore_untrusted_text() {
    let ctx = context(
        &[],
        &["ziip out.zip notes.md"],
        "ziip: command not found",
        "127",
    );
    check(&ctx, &[("zip out", ".zip notes.md")]);
    let ctx = context(
        &[],
        &["git branch -r"],
        "remotes/origin/--force\nremotes/origin/.hidden\nremotes/origin/release;false",
        "0",
    );
    let model = llmfish::compact::Model::load();
    for line in ["git switch ", "git checkout ", "git me"] {
        for (s, _) in model.choices(&ctx, line, &|| false) {
            assert!(safe_suffix(line, &s));
            assert!(!s.contains("--force") && !s.contains("hidden") && !s.contains("false"));
        }
    }
}

#[test]
fn training_examples_include_stop_and_never_use_future_characters() {
    use llmfish::compact::training_vectors;
    let ctx = context(&["dust.txt", "dusk.txt"], &["ls"], "", "0");
    let rows = |cmd: &str| {
        let mut raw = vec![];
        training_vectors(&ctx, cmd, &mut raw).unwrap();
        raw.as_chunks::<70>()
            .0
            .iter()
            .map(|row| {
                row.as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(u16::from_le_bytes)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    let a = rows("cat dust.txt");
    let b = rows("cat dusk.txt");
    assert_eq!(a.len(), "cat dust.txt".len() - 1);
    let cut = "cat dus".len() - 2;
    assert_eq!(&a[cut][..32], &b[cut][..32]);
    assert_ne!(a[cut][32], b[cut][32]);
    assert_eq!(a[cut][34], 1);
    assert_eq!(&a.last().unwrap()[32..], &[0, 0, 0]);
    assert!(training_vectors(&ctx, "cat café", &mut vec![]).is_err());
}

#[test]
fn beam_search_is_interruptible_after_scoring_starts() {
    let model = llmfish::compact::Model::load();
    let count = Cell::new(0);
    let ctx = Context::default();
    let choices = model.choices(&ctx, "git st", &|| {
        count.set(count.get() + 1);
        count.get() >= 4
    });
    assert!(count.get() >= 4 && choices.is_empty());
}

#[test]
fn compact_artifacts_fit_the_ten_megabyte_budget() {
    let bytes: u64 = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/model"))
        .unwrap()
        .map(Result::unwrap)
        .filter(|p| {
            matches!(
                p.path().extension().and_then(|s| s.to_str()),
                Some("tsv" | "bin")
            )
        })
        .map(|p| p.metadata().unwrap().len())
        .sum();
    assert!(bytes <= 10_000_000, "compact model is {bytes} bytes");
}
