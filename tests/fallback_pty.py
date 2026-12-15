"""Opt-in Linux benchmark. Build llmfish and the replay example with terllm first."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import statistics
import subprocess
import time
from collections import defaultdict

from interactive import ROOT, clear, shell, suggest

DIGEST, NAME = (ROOT / "model/teacher.sha256").read_text().split()
WEIGHTS = ROOT / NAME
MODES = {
    "compact": {"LLMFISH_FALLBACK": "0"},
    "v5": {"LLMFISH_MODEL": str(WEIGHTS)},
    "immediate": {"LLMFISH_FALLBACK_DELAY_US": "0"},
    "fallback": {},
}
COMMON = ["git st", "cargo bu"]
# Public command prefixes only. Never send Enter on a prediction.
CANDIDATES = [
    "apt-get",
    "python -m json",
    "find . -type",
    "podman ",
    "ffmpeg ",
    "uname ",
    "top ",
    "javac",
]


def probes():
    # Match the empty temporary directory and disabled history/screen in shell().
    lines = COMMON + CANDIDATES
    data = "".join(json.dumps(dict(cwd="~/project", line=s)) + "\n" for s in lines)
    answers = {}
    for name, flags in [("compact", []), ("v5", [WEIGHTS]), ("fallback", ["--fallback", WEIGHTS])]:
        result = subprocess.run(
            [ROOT / "target/release/examples/replay", *flags],
            input=data,
            text=True,
            check=True,
            stdout=subprocess.PIPE,
        )
        answers[name] = dict(
            zip(lines, (json.loads(row)[0] for row in result.stdout.splitlines()), strict=True)
        )
    deep = [
        p
        for p in CANDIDATES
        if not answers["compact"][p]
        and answers["v5"][p]
        and answers["v5"][p] == answers["fallback"][p]
    ][:4]
    assert len(deep) >= 2, "Need at least two verified compact misses"
    for line in COMMON + deep:
        print(repr(line), *(f"{name}={row[line]!r}" for name, row in answers.items()))
    return answers, deep


def rss_mib(pid):
    fields = Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines()
    return int(next(s for s in fields if s.startswith("Rss:")).split()[1]) / 1024


def sample(mode, answers, deep, n, previous):
    samples = defaultdict(list)
    backend = "fallback" if mode in ("immediate", "previous") else mode
    options = {"LLMFISH_FALLBACK": str(WEIGHTS)} if mode == "previous" else MODES[mode]
    with shell(
        history=0,
        screen=0,
        options=options,
        direct=True,
        executable=previous.resolve() if mode == "previous" else None,
    ) as child:

        def measure(line):
            return suggest(child, line, answers[backend][line])

        # Prime both routes and confirm that each expected completion appears in Fish.
        for line in COMMON + ([] if mode == "compact" else deep):
            measure(line)
            clear(child)
        for i in range(n):
            line = COMMON[i % len(COMMON)]
            samples["common prefix"].append(measure(line))
            suffix = answers[backend][line]
            samples["matched next key"].append(suggest(child, suffix[0], suffix[1:]))
            clear(child)
            miss = deep[i % len(deep)]
            if mode != "compact":
                samples["v5-only prefix"].append(measure(miss))
                clear(child)
            # Type over a would-be fallback before it normally finishes. Measure
            # Fish echo of the new character independently of suggestion time.
            child.send(miss)
            time.sleep(0.003)
            start = time.perf_counter()
            child.send("Z")
            child.expect_exact("Z")
            samples["edit echo"].append(1000 * (time.perf_counter() - start))
            # Fish echoes the character before its edit binding finishes.
            # Allow the binding to return before sending the cancel key.
            time.sleep(0.015)
            clear(child)
        memory = rss_mib(child.pid)
    return samples, memory


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--previous", type=Path, help="Saved llmfish binary with serial fallback")
    args = parser.parse_args()
    os.environ.pop("TEST_TERLLM", None)
    os.environ.pop("LLMFISH_FALLBACK_DELAY_US", None)
    assert hashlib.sha256(WEIGHTS.read_bytes()).hexdigest() == DIGEST
    answers, deep = probes()
    stats = defaultdict(list)
    rss = defaultdict(list)
    modes = list(MODES)
    if args.previous:
        modes.append("previous")
    for mode in [*modes, *reversed(modes)]:
        batch, memory = sample(mode, answers, deep, 50, args.previous)
        for label, values in batch.items():
            stats[mode, label].extend(values)
        rss[mode].append(memory)
    print("Fish PTY, warm, history and screen disabled. Times in ms.")
    print("mode     measurement          n   median    p95")
    for (mode, label), values in stats.items():
        print(
            f"{mode:8} {label:19} {len(values):3} {statistics.median(values):8.3f} {sorted(values)[(len(values)*95-1)//100]:7.3f}"
        )
    for mode, values in rss.items():
        print(
            f"{mode} mean llmfish RSS after warm trials, excluding Fish: {statistics.mean(values):.1f} MiB"
        )


if __name__ == "__main__":
    main()
