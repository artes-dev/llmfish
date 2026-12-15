"""End-to-end context probes in a temporary Fish home. Never accept a generated command."""

from pathlib import Path
import fcntl
import os
import statistics
import subprocess
import tempfile
import time
import pexpect

from interactive import clear, suggest, shell, ready, GHOST, END


def absent(child, line, suffix):
    child.send(line)
    assert child.expect_exact([GHOST + suffix + END, pexpect.TIMEOUT], timeout=0.2) == 1, line
    clear(child)


def fixture(tmp):
    project = Path(tmp) / "project"
    project.mkdir()
    sub = project / "library"
    sub.mkdir()
    (sub / "tile-view.md").write_text("fixture")
    (project / "package.json").write_text(
        '{"scripts":{"verify:quartz":"unused"},"dependencies":{"cobalt-ui":"1"}}'
    )
    (project / "report-bundle.txt").write_text("notes")

    def git(*args):
        subprocess.run(
            [
                "/usr/bin/git",
                "-c",
                "user.name=Tester",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                *args,
            ],
            cwd=project,
            env={"PATH": "/usr/bin:/bin", "HOME": tmp, "GIT_CONFIG_NOSYSTEM": "1"},
            check=True,
        )

    git("init", "-q", "-b", "current-quartz")
    git("add", "report-bundle.txt")
    git("commit", "-qm", "fixture")
    git("branch", "feature/cobalt")
    (project / "report-bundle.txt").write_text("new notes")
    history = Path(tmp) / "fish/fish_history"
    history.parent.mkdir(exist_ok=True)
    items = [f"echo noise-{i}" for i in range(9999)]
    items.insert(4, "echo kyanite-archive")
    items.insert(9500, "echo deep-quartz")
    history.write_text(
        "".join(f"- cmd: {cmd}\n  when: {1600000000+i}\n" for i, cmd in enumerate(items))
    )
    return project


def context():
    with tempfile.TemporaryDirectory() as tmp:
        project = fixture(tmp)
        with shell(state=tmp, history=None, screen=0) as child:
            suggest(child, "echo deep-", "quartz")
            clear(child)
            # A regular prediction takes priority even if a deeper match exists.
            absent(child, "echo kyanite-", "archive")
            child.send("set -g fish_history llmfish_empty_fixture\r")
            ready(child)
            absent(child, "echo deep-", "quartz")
            absent(child, "echo kyanite-", "archive")
        with shell(state=tmp, history=1000, screen=0) as child:
            absent(child, "echo kyanite-", "archive")
        with shell(state=tmp, history=10000, screen=0) as child:
            for line, suffix in [
                ("echo kyanite-", "archive"),
                ("npm run veri", "fy:quartz"),
                ("npm ls cob", "alt-ui"),
                ("git switch fea", "ture/cobalt"),
                ("git push origin curr", "ent-quartz"),
                ("git add rep", "ort-bundle.txt"),
                ("cat library/ti", "le-view.md"),
            ]:
                suggest(child, line, suffix)
                clear(child)
            # A late probe must not survive a change of working directory.
            child.send("cd library\r")
            ready(child)
            absent(child, "npm run veri", "fy:quartz")
            absent(child, "cat library/ti", "le-view.md")
            child.send("cd ..\r")
            ready(child)
            (project / "package.json").write_text('{"scripts":{"new-target":"unused"}}')
            child.send("true\r")
            ready(child)
            suggest(child, "npm run new-", "target")
            clear(child)
            absent(child, "npm run veri", "fy:quartz")
        with shell(
            state=tmp,
            history=20,
            screen=0,
            options={k: "0" for k in ("LLMFISH_PROJECT", "LLMFISH_GIT", "LLMFISH_PATHS")},
        ) as child:
            for line, suffix in [
                ("echo kyanite-", "archive"),
                ("npm run new-", "target"),
                ("git switch fea", "ture/cobalt"),
                ("cat library/ti", "le-view.md"),
            ]:
                absent(child, line, suffix)
        with shell(state=tmp, history=0, screen=3) as child:
            child.send("echo data/zircon.rs:19:4\r")
            child.expect_exact("\rdata/zircon.rs:19:4\r\n")
            ready(child)
            suggest(child, "cat data/zir", "con.rs")
            clear(child)
            absent(child, "echo kyanite-", "archive")
    print("PASS  Fish history, project, Git, diagnostics, lazy paths, opt-outs and refresh")


def workflows():
    with tempfile.TemporaryDirectory() as tmp:
        # Two alternatives follow the same command. The earlier step distinguishes them.
        with shell(state=tmp, history=20, screen=0, personalize=True) as child:
            for color in ["indigo", "indigo", "red", "red", "red"]:
                for cmd in ["echo start-" + color, "echo middle", "echo finish-" + color]:
                    child.send(cmd + "\r")
                    ready(child)
            for cmd in ["echo start-indigo", "echo middle"]:
                child.send(cmd + "\r")
                ready(child)
            suggest(child, "echo finish-", "indigo")
            clear(child)
    print("PASS  personalized two-command context in Fish")


def timing():
    with tempfile.TemporaryDirectory() as tmp:
        fixture(tmp)
        with shell(state=tmp, history=10000, screen=6) as child:
            for name, probes in [
                ("common", [("git st", "atus"), ("cargo bu", "ild")]),
                (
                    "enriched",
                    [
                        ("npm run veri", "fy:quartz"),
                        ("git switch fea", "ture/cobalt"),
                        ("echo kyanite-", "archive"),
                        ("cat library/ti", "le-view.md"),
                    ],
                ),
                ("generated", [("head -n 5 n", "otes"), ("cat /e", "tc")]),
            ]:
                samples = []
                for i in range(100):
                    samples.append(suggest(child, *probes[i % len(probes)]))
                    clear(child)
                print(
                    f"{name} (n=100) median {statistics.median(samples):.2f} ms p95 {sorted(samples)[94]:.2f} ms"
                )
        # Deliberately hold a profile lock across a prompt. The relay and
        # predictor must still work with their immediate in-memory context.
        path = Path(tmp) / "llmfish"
        path.mkdir(mode=0o700, exist_ok=True)
        with (path / "preferences").open("w") as lock:
            os.fchmod(lock.fileno(), 0o600)
            fcntl.flock(lock, fcntl.LOCK_EX)
            with shell(state=tmp, personalize=True) as child:
                suggest(child, "git st", "atus")
                clear(child)
                child.send("echo test-lock\r")
                ready(child)
                suggest(child, "npm run veri", "fy:quartz")
                clear(child)
        print("PASS  prediction, project refresh and exit while preferences are locked")


def startup():
    # Interleave history limits to reduce warm filesystem cache effects.
    with tempfile.TemporaryDirectory() as tmp:
        fixture(tmp)
        samples = {20: [], 1000: [], 10000: []}
        for i in range(12):
            for limit in list(samples)[i % 3 :] + list(samples)[: i % 3]:
                start = time.perf_counter()
                with shell(state=tmp, history=limit, settle=0) as child:
                    samples[limit].append(1000 * (time.perf_counter() - start))
                    suggest(child, "git st", "atus")
                    clear(child)
        for limit, times in samples.items():
            print(
                f"Fish launch to first prompt, limit {limit} (n=12) median {statistics.median(times):.2f} ms"
            )


if __name__ == "__main__":
    context()
    workflows()
    timing()
    startup()
