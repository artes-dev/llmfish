"""Check full-history misses, priority and latency with an isolated 50k-entry history."""

from pathlib import Path
import shlex
import shutil
import statistics
import tempfile
import time

import pexpect

from interactive import END, GHOST, clear, ready, shell, suggest
from context_pty import absent


def fixture(root):
    directory = root / "fish"
    directory.mkdir()
    for namespace, marker in [("fish", "north"), ("alternate", "south")]:
        # The matches predate the largest regular context window. Use an
        # opaque argument prefix so neither model completes the word first.
        early = [
            "orqazw old",
            "vextro browse-nkz-archive",
            "git status --experimental",
            "orqazw " + marker,
            "driftrx --token hidden",
        ]
        with (directory / f"{namespace}_history").open("w") as out:
            for i in range(50_000):
                cmd = early[i] if i < len(early) else f"echo item-{i}"
                out.write(f"- cmd: {cmd}\n  when: {1600000000+i}\n")


def test_fallback():
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        fixture(root)
        with shell(state=tmp, history=None, screen=0) as child:
            suggest(child, "orqazw", " north")
            clear(child)
            suggest(child, "vextro browse-nkz", "-archive")
            clear(child)
            suggest(child, "git st", "atus")
            assert (
                child.expect_exact(
                    [GHOST + "atus --experimental" + END, pexpect.TIMEOUT], timeout=0.15
                )
                == 1
            )
            clear(child)
            absent(child, "driftrx", " --token hidden")
            child.send("set -g fish_history alternate\r")
            ready(child)
            suggest(child, "orqazw", " south")
            clear(child)
            child.send("history delete --exact --case-sensitive 'orqazw south'\r")
            ready(child)
            suggest(child, "orqazw", " old")
            clear(child)
            child.send("builtin history clear\r")
            ready(child)
            absent(child, "orqazw", " old")
        for limit in (0, 20, 1000, 10000):
            with shell(state=tmp, history=limit, screen=0) as child:
                absent(child, "vextro browse-nkz", "-archive")
    print(
        "PASS  newest eligible history, source priority, switch, delete, clear and numeric limits"
    )


def test_slow_reader():
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        fixture(root)
        # Only the noninteractive export pauses. Observe imports without recording commands.
        wrapper = root / "wrapped-fish"
        wrapper.write_text(
            '#!/bin/sh\nif [ "$1" = "--no-config" ]; then\n'
            '  echo read >> "$HOME/reads"\n'
            '  while [ -d "$HOME" ] && [ ! -e "$HOME/resume" ]; do sleep 0.02; done\nfi\n'
            + "exec "
            + shlex.quote(shutil.which("fish"))
            + ' "$@"\n'
        )
        wrapper.chmod(0o700)
        reads = root / "reads"
        with shell(
            state=tmp, history="all", screen=0, direct=True, options={"LLMFISH_FISH": str(wrapper)}
        ) as child:
            suggest(child, "git st", "atus")
            clear(child)
            assert not reads.exists()
            child.send("orqazw")
            for _ in range(200):
                if reads.exists():
                    break
                time.sleep(0.01)
            assert reads.exists()
            clear(child)
            # A prediction must succeed before releasing the blocked import.
            suggest(child, "cargo bu", "ild")
            (root / "resume").touch()
            assert child.expect_exact([GHOST + " north" + END, pexpect.TIMEOUT], timeout=0.2) == 1
            clear(child)
            for _ in range(3):
                suggest(child, "orqazw", " north")
                clear(child)
            assert reads.read_text().splitlines() == ["read"]
    print(
        "PASS  lazy import, responsive while blocked, stale results discarded, one import per store"
    )


def timing():
    def report(name, samples):
        print(
            f"{name} (n={len(samples)}) median {statistics.median(samples):.2f} ms "
            f"p95 {sorted(samples)[(95 * len(samples) - 1) // 100]:.2f} ms"
        )

    with tempfile.TemporaryDirectory() as tmp:
        fixture(Path(tmp))
        first, fallback = [], []
        common = {1000: [], None: []}
        matching = {1000: [], None: []}
        # Alternate which mode gets the warm filesystem and scheduler.
        for limit in [1000, None, None, 1000] * 2:
            with shell(state=tmp, history=limit, screen=0) as child:
                if limit is None:
                    first.append(suggest(child, "orqazw", " north"))
                    clear(child)
                    for _ in range(25):
                        fallback.append(suggest(child, "orqazw", " north"))
                        clear(child)
                for _ in range(25):
                    for line, suffix in [("git st", "atus"), ("cargo bu", "ild")]:
                        common[limit].append(suggest(child, line, suffix))
                        matching[limit].append(suggest(child, suffix[0], suffix[1:]))
                        clear(child)
        print(f"First 50k lookup (n={len(first)}) median {statistics.median(first):.2f} ms")
        report("Warm fallback", fallback)
        for limit in common:
            report(f"Common, history={limit or 'all'}", common[limit])
            report(f"Next key, history={limit or 'all'}", matching[limit])


if __name__ == "__main__":
    test_fallback()
    test_slow_reader()
    timing()
