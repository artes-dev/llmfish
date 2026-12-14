use llmfish::{
    Context,
    profile::Profile,
    sources::{Catalog, Kind, files, git, history::History, project::Projects},
};
use std::{
    fs,
    os::unix::fs::symlink,
    process::Command,
    sync::{Arc, Mutex},
};

fn specific(ctx: &Context, line: &str) -> String {
    ctx.sources.predict(ctx, line).unwrap_or_default()
}

#[test]
fn history_index_bounds_updates_and_lock_contention() {
    let mut ctx = Context::default();
    let mut table = History::default();
    let mut older = (0..9980)
        .map(|i| format!("echo noise{i}"))
        .collect::<Vec<_>>();
    older[9979] = "report missing-99".into();
    older[13] = "echo password-777".into();
    older[12] = " echo ignored".into();
    older[11] = "echo multiline\nsecond".into();
    older[10] = "rm important.txt".into();
    let mut recent = (0..20).map(|i| format!("ls local{i}")).collect::<Vec<_>>();
    table.refresh(&recent, Some(&older), 10000);
    let shared = Arc::new(Mutex::new(table));
    ctx.sources.history = Some(shared.clone());
    assert_eq!(specific(&ctx, "report mis"), "sing-99");
    for line in [
        "report missing-99",
        "rm im",
        "echo pass",
        "echo ign",
        "echo mul",
        "echo noi",
    ] {
        assert!(specific(&ctx, line).is_empty(), "{line}");
    }
    let mut held = shared.lock().unwrap();
    assert!(specific(&ctx, "report mis").is_empty());
    recent.pop();
    recent.insert(0, "pwd".into());
    held.refresh(&recent, None, 10000);
    drop(held);
    assert!(specific(&ctx, "report mis").is_empty());
    assert_eq!(specific(&ctx, "ls local19"), "");
    shared.lock().unwrap().refresh(&[], Some(&[]), 10000);
    assert!(specific(&ctx, "echo noise999").is_empty());
}

#[test]
fn old_history_defers_to_syntax_and_local_names() {
    let mut ctx = Context::from_parts(".", vec!["board.txt".into()], &[], "", "0");
    let mut index = History::default();
    let older = [
        "git switch topic",
        "pip install click",
        "mv boat.txt old/",
        "git add --all",
    ]
    .map(String::from);
    index.refresh(&[], Some(&older), 1000);
    ctx.sources.history = Some(Arc::new(Mutex::new(index)));
    for line in ["git swi", "pip install c", "mv boa", "git add"] {
        assert!(specific(&ctx, line).is_empty(), "{line}");
    }
    assert_eq!(specific(&ctx, "git switch to"), "pic");
    assert_eq!(specific(&ctx, "pip install cl"), "ick");
}

#[test]
fn project_refreshes_and_never_completes_from_values() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("package.json"),r#"{"scripts":{"preview:dist":"echo contents","--flag":"x","bad|script":"y"},"devDependencies":{"@org/formatter":"file:x"}}"#).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[features]\nfast-ui=[]\n[dependencies]\nvectorlib='1'",
    )
    .unwrap();
    fs::write(
        root.join("pyproject.toml"),
        "[project]\ndependencies = [\n 'colorlib>=1',\n \"testing-kit[dev]\",\n]\n[project.scripts]\ncompiletool='unused'",
    )
    .unwrap();
    fs::write(root.join("requirements.txt"), "parsekit>=1\n").unwrap();
    fs::write(
        root.join("Makefile"),
        "verify-local: lint\n\tmalicious: abc\n",
    )
    .unwrap();
    fs::write(root.join("go.mod"), "require example.org/module v1.0.0").unwrap();
    let mut projects = Projects::default();
    let mut ctx = Context::default();
    ctx.sources.project = Arc::new(projects.load(root));
    for (line, want) in [
        ("npm run prev", "iew:dist"),
        ("npm ls @org/fo", "rmatter"),
        ("cargo check --features fa", "st-ui"),
        ("cargo tree -p vec", "torlib"),
        ("pip show par", "sekit"),
        ("pip show color", "lib"),
        ("pip show testing", "-kit"),
        ("uv run com", "piletool"),
        ("make veri", "fy-local"),
        ("go list -m example.org/mo", "dule"),
    ] {
        assert_eq!(specific(&ctx, line), want, "{line}");
    }
    for line in [
        "npm run ec",
        "npm run --",
        "npm run ba",
        "cat prev",
        "make ma",
        "npm run preview:dist",
    ] {
        assert!(specific(&ctx, line).is_empty(), "{line}");
    }
    fs::write(
        root.join("package.json"),
        r#"{"scripts":{"different":"hello"}}"#,
    )
    .unwrap();
    ctx.sources.project = Arc::new(projects.load(root));
    assert_eq!(specific(&ctx, "npm run dif"), "ferent");
    assert!(specific(&ctx, "npm run prev").is_empty());
    fs::rename(root.join("package.json"), root.join("data")).unwrap();
    symlink("data", root.join("package.json")).unwrap();
    ctx.sources.project = Arc::new(projects.load(root));
    assert!(specific(&ctx, "npm run dif").is_empty());
}

#[test]
fn git_branches_dirty_paths_and_cancellation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let git = |args: &[&str]| {
        let res = Command::new("/usr/bin/git")
            .current_dir(root)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "user.name=Fixture",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            res.status.success(),
            "{:?}",
            String::from_utf8_lossy(&res.stderr)
        );
    };
    git(&["init", "-q", "-b", "feature/robot"]);
    let mut ctx = Context::default();
    ctx.sources.git = Arc::new(git::inspect(root, &|| false));
    assert_eq!(specific(&ctx, "git push origin fe"), "ature/robot");
    fs::write(root.join("report.md"), "ok").unwrap();
    git(&["add", "report.md"]);
    git(&["commit", "-qm", "example"]);
    git(&["branch", "review/other"]);
    ctx.sources.git = Arc::new(git::inspect(root, &|| false));
    assert_eq!(specific(&ctx, "git switch rev"), "iew/other");
    assert_eq!(specific(&ctx, "git push origin fe"), "ature/robot");
    assert_eq!(specific(&ctx, "git add rep"), "");
    fs::write(root.join("report.md"), "changed file").unwrap();
    ctx.sources.git = Arc::new(git::inspect(root, &|| false));
    assert_eq!(specific(&ctx, "git add rep"), "ort.md");
    ctx.sources.git = Arc::new(git::inspect(root, &|| true));
    assert!(specific(&ctx, "git add rep").is_empty());
}

#[test]
fn typed_nested_paths_stay_below_the_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("src/gui/widgets")).unwrap();
    fs::write(root.join("src/gui/color.rs"), "").unwrap();
    symlink("src/gui", root.join("link")).unwrap();
    symlink("color.rs", root.join("src/gui/fake.rs")).unwrap();
    for line in [
        "cat ../out/fo",
        "cat /etc/hos",
        "cat .ssh/my",
        "rm src/gui/c",
        "cd a/b/c/d/e/f/g/x",
    ] {
        assert!(files::parent_query(line).is_none(), "{line}");
    }
    let mut ctx = Context::default();
    ctx.sources.nested = Arc::new(files::list(root, "src/gui"));
    assert_eq!(specific(&ctx, "cat ./src/gui/co"), "lor.rs");
    assert_eq!(specific(&ctx, "cd src/gui/wi"), "dgets");
    assert!(specific(&ctx, "cat src/gui/fa").is_empty());
    ctx.sources.nested = Arc::new(files::list(root, "link"));
    assert!(specific(&ctx, "cat src/gui/co").is_empty());
}

#[test]
fn screen_extracts_typed_operands_and_never_options() {
    let ctx = Context::from_parts(
        ".",
        vec![],
        &[],
        " --> lib/math.rs:10:3\nserver-alpha.service failed\n--force.service\nunsafe;name.py:20:8\n.env:4:5",
        "1",
    );
    assert_eq!(specific(&ctx, "cat lib/ma"), "th.rs");
    assert_eq!(specific(&ctx, "systemctl status ser"), "ver-alpha.service");
    for line in [
        "rm lib/ma",
        "systemctl status --",
        "cat un",
        "cat .e",
        "sudo lib/ma",
    ] {
        assert!(specific(&ctx, line).is_empty());
    }
    let ctx = Context::from_parts(
        ".",
        vec![],
        &["docker ps".into()],
        "CONTAINER ID NAMES\nfeedcafe local swarm-job",
        "0",
    );
    assert_eq!(specific(&ctx, "docker logs swa"), "rm-job");
    assert_eq!(specific(&ctx, "docker inspect fee"), "dcafe");
    let mut catalog = Catalog::default();
    for input in [
        "--no-verify",
        "foo;ls",
        "../data",
        "report/../private",
        ".hidden",
        "/etc/file",
    ] {
        catalog.add(Kind::Branch, input);
    }
    let mut ctx = Context::default();
    ctx.sources.git = Arc::new(catalog);
    assert!(specific(&ctx, "git switch fo").is_empty());
}

#[test]
fn second_previous_command_disambiguates_personal_workflows() {
    let sequence =
        |older: &str, cmd: &str| vec![older.to_string(), "git status".into(), cmd.to_string()];
    let mut rows = vec![sequence("cargo fmt", "cargo test --lib"); 2];
    rows.extend(vec![sequence("cargo build", "cargo test --release"); 3]);
    let one = Profile::simulated("/fixture", &["git status".into()], &rows);
    let two = Profile::simulated(
        "/fixture",
        &["git status".into(), "cargo fmt".into()],
        &rows,
    );
    assert_eq!(one.predict("cargo test --").as_deref(), Some("release"));
    assert_eq!(two.predict("cargo test --").as_deref(), Some("lib"));
}
