"""Real Fish and model tests in an isolated PTY. Requires Python and pexpect."""
import os
import statistics
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

import pexpect

ROOT = Path(__file__).resolve().parents[1]
GHOST = "\x1b7\x1b[90m"
END = "\x1b8"
CANCEL = "\x03"


def ready(child, prompt="TEST> "):
    # Respond to terminal identification and cursor queries from Fish 4.9.
    child.expect_exact("\x1b[0c")
    child.send("\x1b[1;1R\x1b[?1;2c")
    child.expect_exact(prompt)
    time.sleep(0.12)


@contextmanager
def shell(history=20, screen=6):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        functions = root / "fish/functions"
        functions.mkdir(parents=True)
        (functions / "llmfish.fish").symlink_to(ROOT / "functions/llmfish.fish")
        (root / "fish/config.fish").write_text(
            'set -g fish_greeting\nfunction fish_prompt; echo -n "TEST> "; end\n'
        )
        cwd = root / "project"
        cwd.mkdir()
        env = dict(os.environ, HOME=tmp, XDG_CONFIG_HOME=tmp, XDG_DATA_HOME=tmp, XDG_CACHE_HOME=tmp,
                   TERM="xterm-256color", LLMFISH_HISTORY=str(history),
                   LLMFISH_SCREEN_LINES=str(screen))
        for variable in ("LLMFISH_ACTIVE", "LLMFISH_MODEL", "fish_private_mode", "fish_history"):
            env.pop(variable, None)
        p = pexpect.spawn("fish", ["-c", "llmfish"], env=env, cwd=str(cwd),
                          encoding="utf-8", timeout=8, dimensions=(24, 100))
        p.delaybeforesend = 0
        try:
            p.expect_exact("\x1b[0c")
            p.send("\x1b[?1;2c")
            ready(p)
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


def benchmark():
    def report(label, samples):
        print(f"{label} (n={len(samples)})  median {statistics.median(samples):.2f} ms"
              f"  p95 {sorted(samples)[int(.95*len(samples))-1]:.2f} ms")

    with shell() as p:
        samples, continued = [], []
        for _ in range(10):
            for prefix, rest in [("git st", "atus"), ("cargo bu", "ild")]:
                samples.append(suggest(p, prefix, rest))
                continued.append(suggest(p, rest[0], rest[1:]))
                clear(p)
        report("Warm prefix → visible suggestion", samples)
        report("Matching next key → visible remainder", continued)


if __name__ == "__main__":
    model_only()
    interactive()
    screen_context()
    benchmark()
