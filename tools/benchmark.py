"""Compare warm prefix predictions with the plugin's actual fallback and safety policy."""

import argparse
import itertools
import json
import statistics
import subprocess

import teacher
from corpus import MODEL, ROOT, benchmark


def replay(rows, mode, executable=None):
    args = [executable or ROOT / "target/release/examples/replay"]
    if mode in ("fallback", "serial", "fallback-stats"):
        args.append(f"--{mode}")
    if mode != "compact":
        args.append(teacher.WEIGHTS)
    # Never pass the untyped target to inference.
    lines = "".join(teacher.prompt(row) + "\n" for row in rows)
    result = subprocess.run(args, input=lines, text=True, stdout=subprocess.PIPE, check=True)
    return list(zip(rows, map(json.loads, result.stdout.splitlines()), strict=True))


def report(name, results):
    shown = exact = useful = saved = remaining = 0
    times = []
    for row, (suffix, ns) in results:
        want = row["cmd"][len(row["line"]) :]
        times.append(ns / 1000)
        remaining += len(want)
        shown += bool(suffix)
        exact += suffix == want
        if suffix and want.startswith(suffix):
            useful += 1
            saved += max(0, len(suffix) - 1)  # one key to accept
    n = len(times)
    print(
        f"{name:13} {n:4} {100*shown/n:6.1f} {100*exact/n:6.1f} {100*useful/max(1,shown):6.1f}"
        f" {100*saved/max(1,remaining):6.1f} {statistics.median(times):10.2f}"
        f" {sorted(times)[(95*n-1)//100]:10.2f}"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--compare", action="store_true")
    parser.add_argument("--previous", help="Also replay with an earlier compact replay executable")
    parser.add_argument("--dev", action="store_true")
    parser.add_argument("--seed", type=int, help="Resample names, prefixes and copy cases")
    args = parser.parse_args()
    rows = list(benchmark("dev" if args.dev else "test", args.seed))
    build = ["cargo", "build", "--release", "--locked", "--example", "replay"]
    if args.compare:
        teacher.verify()
        build += ["--features", "terllm"]
    subprocess.run(build, cwd=ROOT, check=True)
    size = sum(p.stat().st_size for p in MODEL.iterdir() if p.suffix in (".tsv", ".bin"))
    print(
        f"Split {'dev' if args.dev else 'test'}, seed {args.seed if args.seed is not None else 'default'}"
    )
    print(f"Compact model {size:,} bytes")
    modes = ["compact"]
    if args.compare:
        print(f"terllm v5 GGUF {teacher.WEIGHTS.stat().st_size:,} bytes (SHA-256 {teacher.DIGEST})")
        modes = ["terllm v5", "compact", "fallback"]
    if args.previous:
        modes.insert(modes.index("compact"), "previous compact")
    for mode in modes:
        print(mode, flush=True)
        if mode == "previous compact":
            results = replay(rows, "compact", args.previous)
        else:
            results = replay(rows, mode)
        print("group            n  shown  exact   prec  saved median(us)    p95(us)")
        for group, items in itertools.groupby(
            sorted(results, key=lambda pair: pair[0]["group"]), key=lambda pair: pair[0]["group"]
        ):
            report(group, list(items))
        incomplete = [r for r in results if r[0]["group"] != "stop"]
        report("incomplete", incomplete)
        report("shown only", [r for r in incomplete if r[1][0]])
        print(
            "Useful suggestions",
            sum(bool(s) and r["cmd"].startswith(r["line"] + s) for r, (s, _) in incomplete),
        )
        print("Entire suffix correct", sum(r["cmd"] == r["line"] + s for r, (s, _) in incomplete))
        print(
            "Incorrect suggestions",
            sum(bool(s) and not r["cmd"].startswith(r["line"] + s) for r, (s, _) in incomplete),
        )
