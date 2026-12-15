"""Real Fish and model tests in an isolated PTY. Requires Python and pexpect."""
import os
import statistics
import tempfile
import time
from contextlib import contextmanager, nullcontext
from pathlib import Path

import pexpect

ROOT = Path(__file__).resolve().parents[1]
GHOST = "\x1b7\x1b[90m"
END = "\x1b8"
CANCEL = "\x03"


def ready(child, prompt="TEST> ", settle=0.12):
    # Respond to terminal identification and cursor queries from Fish 4.9.
    child.expect_exact("\x1b[0c")
    child.send("\x1b[1;1R\x1b[?1;2c")
    child.expect_exact(prompt)
    time.sleep(settle)


@contextmanager
def shell(history=20, screen=6, *, state=None, personalize=False, options=None, settle=0.12,
          direct=False, executable=None):
    with (tempfile.TemporaryDirectory() if state is None else nullcontext(state)) as tmp:
        root = Path(tmp)
        functions = root / "fish/functions"
        functions.mkdir(parents=True, exist_ok=True)
        if not (functions / "llmfish.fish").exists():
            (functions / "llmfish.fish").symlink_to(ROOT / "functions/llmfish.fish")
        (root / "fish/config.fish").write_text(
            'set -g fish_greeting\nfunction fish_prompt; echo -n "TEST> "; end\n'
        )
        cwd = root / "project"
        cwd.mkdir(exist_ok=True)
        env = dict(os.environ, HOME=tmp, XDG_CONFIG_HOME=tmp, XDG_DATA_HOME=tmp, XDG_CACHE_HOME=tmp,
                   XDG_STATE_HOME=tmp, LLMFISH_PERSONALIZE="1" if personalize else "0",
                   TERM="xterm-256color", LLMFISH_HISTORY=str(history),
                   LLMFISH_SCREEN_LINES=str(screen))
        for variable in ("LLMFISH_ACTIVE", "LLMFISH_MODEL", "LLMFISH_FALLBACK", "fish_private_mode", "fish_history"):
            env.pop(variable, None)
        if history is None:
            env.pop("LLMFISH_HISTORY")
        for name in ("LLMFISH_GIT", "LLMFISH_PATHS", "LLMFISH_PROJECT"):
            env.pop(name, None)
        if options:
            env.update(options)
        backend = os.environ.get("TEST_TERLLM")
        if backend in ("1", "fallback"):
            key = "LLMFISH_MODEL" if backend == "1" else "LLMFISH_FALLBACK"
            env[key] = str(ROOT / ".cache/terllm-v5.gguf")
        elif backend == "compact":
            env["LLMFISH_FALLBACK"] = "0"
        binary = executable or ROOT / "target/release/llmfish"
        exe, args = (str(binary), []) if direct else ("fish", ["-c", "llmfish"])
        p = pexpect.spawn(exe, args, env=env, cwd=str(cwd),
                          encoding="utf-8", timeout=8, dimensions=(24, 100))
        p.delaybeforesend = 0
        try:
            p.expect_exact("\x1b[0c")
            p.send("\x1b[?1;2c")
            ready(p, settle=settle)
            yield p
            p.send("exit 0\r")
            p.expect(pexpect.EOF)
            p.close()
            assert p.exitstatus == 0, (p.exitstatus,p.signalstatus,p.before[-350:])
        finally:
            if p.isalive():
                p.close(force=True)


def suggest(p, line, suffix):
    start = time.perf_counter()
    p.send(line)
    p.expect_exact(GHOST + suffix + END)
    return 1000 * (time.perf_counter() - start)


def clear(p):
    p.send(CANCEL)
    p.expect_exact("\x1b[K")
    time.sleep(0.015)


def quiet(p):
    assert p.expect_exact([GHOST, pexpect.TIMEOUT], timeout=0.15) == 1


def npm_completion():
    # A stub makes an unwanted invocation observable even if stderr is hidden.
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        npm = root / "npm"
        npm.write_text(
            '#!/bin/sh\n'
            'if [ "$*" = run ] && [ -f ../package.json ]; then\n'
            '    printf "  verify:fixture\\n    echo from-parent\\n"\n'
            '    exit 0\n'
            'fi\n'
            'echo "$*" >> "$HOME/calls"\n'
            'echo "fixture npm diagnostic" >&2\n'
        )
        npm.chmod(0o700)
        options = {"PATH": tmp + os.pathsep + os.environ["PATH"]}
        calls = root / "calls"

        def submit(child, expected):
            child.send("\r")
            child.expect_exact("fixture npm diagnostic")
            ready(child)
            assert calls.read_text().splitlines() == [expected]
            calls.unlink()

        with shell(state=tmp, history=0, screen=0, options=options) as child:
            child.send("npm run \t")
            assert child.expect_exact(["fixture npm diagnostic", pexpect.TIMEOUT], timeout=0.25) == 1
            assert not calls.exists()
            child.send("probe")
            submit(child, "run probe")
            project = root / "project"
            (project / "package.json").write_text('{"scripts":{"verify:fixture":"echo local"}}')
            child.send("npm run ver\t")
            submit(child, "run verify:fixture")
            (project / "sub").mkdir()
            child.send("cd sub\r")
            ready(child)
            child.send("npm run ver\t")
            submit(child, "run verify:fixture")
            child.send("npm run --if-p\t")
            submit(child, "run --if-present")

        completions = root / "fish/completions"
        completions.mkdir(exist_ok=True)
        (completions / "npm.fish").write_text("complete -c npm -f -a custom-action\n")
        with shell(state=tmp, history=0, screen=0, options=options) as child:
            child.send("npm cust\t")
            submit(child, "custom-action")
    print("PASS  npm Tab outside projects, scripts, parent manifest, flags, user completions and Enter")


def interactive():
    with shell() as p:
        suggest(p, "git sta", "tus")
        p.send("\x1b[C")
        p.expect_exact("git status")
        clear(p)
        suggest(p, "cargo bu", "ild")
        p.send("\x06")
        p.expect_exact("cargo build")
        clear(p)
        suggest(p, "git sta", "tus")
        p.send("z")
        # Fish may repaint the old prefix for syntax highlighting before
        # consuming the new key. Inspect the overlay after the edit is visible.
        p.expect_exact("z")
        quiet(p)
        p.send("\x7f")
        p.expect_exact(GHOST + "tus" + END)
        clear(p)
        p.send(" git sta")
        quiet(p)
        clear(p)
        p.send("echo llmfish-strawberry\r")
        ready(p)
        suggest(p, "echo llmfish-str", "awberry")
        p.send("\r")
        p.expect_exact("\rllmfish-str\r\n")
        ready(p)
        p.send("read -s -P 'INPUT> ' response\r")
        ready(p, "INPUT> ")
        p.send("git sta")
        quiet(p)
        p.send("\r")
        ready(p)
        p.setwinsize(40, 120)
        p.expect_exact("\x1b[0c")
        p.send("\x1b[1;7R\x1b[?1;2c")
        time.sleep(0.05)
        suggest(p, "git sta", "tus")
        clear(p)
    print("PASS  accept, edit, backspace, private prefix, history, Enter, silent read, resize")


def model_only():
    with shell(history=0, screen=0) as p:
        p.send("echo $fish_autosuggestion_enabled $LLMFISH_HISTORY $LLMFISH_SCREEN_LINES\r")
        p.expect_exact("\r0 0 0\r\n")
        ready(p)
        for prefix, suffix in [("git sta", "tus"), ("cargo bu", "ild")]:
            suggest(p, prefix, suffix)
            clear(p)
    print("PASS  model suggestions with Fish autosuggestions, history and screen disabled")


def selective_fallback():
    with shell(history=0, screen=0) as child:
        suggest(child, "find . -type", " f")
        clear(child)
        child.send("apt-get")
        # Earlier edits such as "ap" can legitimately show "t". Check the
        # final prefix's rejected v5 suffix across the whole input burst.
        match = child.expect_exact([GHOST + " update" + END, pexpect.TIMEOUT], timeout=0.5)
        assert match == 1, "v5 extended apt-get without supporting context"
        clear(child)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / "project").mkdir()
        (root / "project/README.md").touch()
        (root / "fish").mkdir()
        # The saved match is older than the regular 1,000-command window.
        with (root / "fish/fish_history").open("w") as out:
            out.write("- cmd: cat README.md notes.md\n  when: 1600000000\n")
            for i in range(1200):
                out.write(f"- cmd: echo item-{i}\n  when: {1600000001+i}\n")
        with shell(state=tmp, history=None, screen=0) as child:
            suggest(child, "cat README.md", " notes.md")
            clear(child)
    print("PASS  v5 suggestion, abstention and full history after a skipped decode")


def default_backend():
    # Launch the binary as autorun does, outside the checkout. No competing
    # sources should supply the v5-only suggestion.
    for options in ({}, {"LLMFISH_FALLBACK": "0"}):
        with shell(history=0, screen=0, direct=True, options=options) as child:
            suggest(child, "git st", "atus")
            clear(child)
            maps = Path(f"/proc/{child.pid}/maps").read_text()
            assert ("terllm-v5.gguf" in maps) == (not options)
            if not options:
                suggest(child, "find . -type", " f")
                clear(child)
    print("PASS  v5 loaded by default and absent with LLMFISH_FALLBACK=0")


def screen_context():
    # No file named bagel.txt exists and Fish history is not sent to the model.
    for rows in (0, 1):
        with shell(history=0, screen=rows) as p:
            # Starting Fish and loading the model are independent. Wait for an
            # actual prediction in both sessions before comparing screen input.
            suggest(p, "git sta", "tus")
            clear(p)
            p.send("echo bagel.txt\r")
            p.expect_exact("\rbagel.txt\r\n")
            ready(p)
            if rows:
                suggest(p, "cat bag", "el.txt")
            else:
                p.send("cat bag")
                match = p.expect_exact([GHOST + "el.txt" + END, pexpect.TIMEOUT], timeout=1.0)
                assert match == 1, "unexpected filename with screen and history disabled"
            clear(p)
    print("PASS  changing only screen context changes a model prediction")


def personalization():
    import subprocess
    with tempfile.TemporaryDirectory() as tmp:
        profile = Path(tmp) / "llmfish/preferences"
        with shell(state=tmp, personalize=True, history=0) as p:
            p.send("echo disabled\r")
            ready(p)
        assert not profile.exists()
        with shell(state=tmp, personalize=True, history=1) as p:
            for cmd in ["echo learned-melon", "echo learned-melon", "false", " echo hidden", "echo password", "echo distinct"]:
                p.send(cmd + "\r")
                ready(p)
            saved = profile.read_text()
            assert saved.count("echo learned-melon") == 2, saved
            assert not any(word in saved for word in ("false", "hidden", "password"))
            assert profile.stat().st_mode & 0o777 == 0o600
        with shell(state=tmp, personalize=True, history=1, screen=0) as p:
            suggest(p, "echo learned-m", "elon")
            clear(p)
        subprocess.run([ROOT / "target/release/llmfish", "--forget"], check=True,
                       env=dict(os.environ, XDG_STATE_HOME=tmp))
        assert not profile.exists()
    print("PASS  opt-in preferences, disabled history, sensitive and failed commands, restart and forget")


def benchmark():
    def report(label, samples):
        print(f"{label} (n={len(samples)})  median {statistics.median(samples):.2f} ms"
              f"  p95 {sorted(samples)[int(.95*len(samples))-1]:.2f} ms")

    with shell() as p:
        samples, continued = [], []
        for _ in range(50):
            for prefix, rest in [("git st", "atus"), ("cargo bu", "ild")]:
                samples.append(suggest(p, prefix, rest))
                continued.append(suggest(p, rest[0], rest[1:]))
                clear(p)
        report("Warm prefix → visible suggestion", samples)
        report("Matching next key → visible remainder", continued)
    if not os.environ.get("TEST_TERLLM"):
        # Neither prefix has a ranked candidate or a long enough fragment.
        # Their continuations require the character network.
        with shell(history=0, screen=0) as p:
            samples = []
            for _ in range(50):
                for prefix, rest in [("head -n 5 n", "otes"), ("cat /e", "tc")]:
                    samples.append(suggest(p, prefix, rest))
                    clear(p)
            report("Character generator → visible suggestion", samples)


if __name__ == "__main__":
    if os.environ.get("TEST_TERLLM") == "default":
        default_backend()
    model_only()
    interactive()
    screen_context()
    if os.environ.get("TEST_TERLLM") in ("fallback", "default"):
        selective_fallback()
    if not os.environ.get("TEST_TERLLM"):
        npm_completion()
        personalization()
    benchmark()
