"""Compare compact, v5 and both fallback policies on matched prefixes."""

import statistics
import subprocess

import teacher
from benchmark import replay
from corpus import MODEL, ROOT, benchmark

SEEDS = (47471, 94823, 108577, 2601214)
FRESH = 9283471
MODES = ("compact", "v5", "serial", "fallback")


def run():
    teacher.verify()
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--features", "terllm", "--example", "replay"],
        cwd=ROOT,
        check=True,
    )
    for i, seed in enumerate((*SEEDS, FRESH)):
        targets = list(benchmark("test", seed))
        # Each mode starts with a fresh model. Alternate the order across seeds.
        results = {
            m: replay(targets, "fallback-stats" if m == "fallback" else m)
            for m in (MODES if i % 2 == 0 else reversed(MODES))
        }
        yield seed, results


def paired(results):
    for c, v, old, new in zip(*(results[m] for m in MODES), strict=True):
        row = c[0]
        assert row == v[0] == old[0] == new[0]
        assert row["cmd"].startswith(row["line"])
        assert len(row["line"]) >= 2 and "<|" not in row["line"]
        suffix, ns, invoked = new[1]
        if c[1][0]:
            assert c[1][0] == old[1][0] == suffix, "Fallback replaced a compact prediction"
            assert not invoked, "Unnecessary v5 call"
        yield row, c[1], v[1], old[1], (suffix, ns), invoked


def show(label, cases, mode):
    n = len(cases)
    shown = useful = exact = saved = remaining = 0
    times = []
    for item in cases:
        row = item[0]
        suffix, ns = item[mode]
        want = row["cmd"][len(row["line"]) :]
        times.append(ns / 1e6)
        shown += bool(suffix)
        exact += want == suffix
        remaining += len(want)
        if suffix and want.startswith(suffix):
            useful += 1
            saved += len(suffix) - 1
    times.sort()
    print(
        f"{label:<21} {n:5} {shown:5} {useful:5} {shown-useful:5} {exact:5} "
        f"{100*shown/n:6.2f} {100*useful/max(shown,1):6.2f} {100*exact/n:6.2f} "
        f"{100*saved/max(remaining,1):6.2f} {statistics.median(times):8.3f} "
        f"{times[(95*n-1)//100]:8.3f} {statistics.mean(times):8.3f}"
    )


def report(samples):
    size = sum(p.stat().st_size for p in MODEL.iterdir() if p.suffix in (".tsv", ".bin"))
    print(
        f"Compact {size:,} bytes. v5 {teacher.WEIGHTS.stat().st_size:,} bytes. Both {size+teacher.WEIGHTS.stat().st_size:,} bytes."
    )
    print(f"v5 SHA-256 {teacher.DIGEST}")
    print(
        "Coverage, precision, full matches, remaining keys saved in %. Rust prediction times in ms."
    )
    print(
        "Latency includes abstentions unless labeled shown. Prompt prefill excluded for v5, deferred for fallback."
    )
    print(
        "                       cases shown  good wrong exact  cover   prec   full  saved   median      p95     mean"
    )
    all_rows, fresh = [], []
    for seed, results in samples:
        rows = list(paired(results))
        incomplete = [r for r in rows if r[0]["group"] != "stop"]
        (fresh if seed == FRESH else all_rows).extend(rows)
        for mode, name in enumerate(MODES, 1):
            show(f"{seed} {name}", incomplete, mode)
        print(flush=True)
    summarize("Original four seeds", all_rows)
    summarize(f"Fresh sample {FRESH}", fresh)


def summarize(label, all_rows):
    print(label)
    stops = [r for r in all_rows if r[0]["group"] == "stop"]
    tasks = [r for r in all_rows if r[0]["group"] != "stop"]
    for mode, name in enumerate(MODES, 1):
        show(f"pooled {name}", tasks, mode)
    print()
    hits = [r for r in tasks if r[1][0]]
    misses = [r for r in tasks if not r[1][0]]
    show("fallback compact hit", hits, 4)
    show("serial compact miss", misses, 3)
    show("fallback compact miss", misses, 4)
    show("fallback v5 invoked", [r for r in misses if r[5]], 4)
    show("fallback v5 shown", [r for r in misses if r[5] and r[4][0]], 4)
    print(
        "v5 calls skipped on compact misses (incomplete / complete)",
        sum(not r[5] for r in misses),
        "/",
        sum(not r[1][0] and not r[5] for r in stops),
    )
    for m in (3, 4):
        useful = [r for r in misses if r[m][0] and r[0]["cmd"].startswith(r[0]["line"] + r[m][0])]
        print(
            MODES[m - 1],
            "useful additions saving at least one key, total keys saved",
            sum(len(r[m][0]) > 1 for r in useful),
            sum(len(r[m][0]) - 1 for r in useful),
        )
    print()
    for mode, name in enumerate(MODES, 1):
        show(f"shown {name}", [r for r in tasks if r[mode][0]], mode)
    print()
    for mode, name in enumerate(MODES, 1):
        show(
            f"workflow {name}",
            [r for r in tasks if r[0]["group"] not in ("cheats", "files", "screen", "repeat")],
            mode,
        )
    print()
    print("Complete lines, unwanted extensions, correct abstentions, latency median/p95 in ms")
    for mode, name in enumerate(MODES, 1):
        extensions = sum(bool(r[mode][0]) for r in stops)
        times = sorted(r[mode][1] / 1e6 for r in stops)
        print(
            f"{name} {len(stops)} {extensions} {100*(1-extensions/len(stops)):.2f}% {statistics.median(times):.3f} {times[(95*len(stops)-1)//100]:.3f}"
        )
    print()
    print("Percentage of all incomplete cases with a useful prediction by each deadline")
    print("mode          3ms   15ms   30ms   50ms  total")
    for mode, name in enumerate(MODES, 1):
        times = [
            r[mode][1] / 1e6
            for r in tasks
            if r[mode][0] and r[0]["cmd"].startswith(r[0]["line"] + r[mode][0])
        ]
        shares = [
            100 * sum(t <= limit for t in times) / len(tasks)
            for limit in (3, 15, 30, 50, float("inf"))
        ]
        print(f"{name:10}", " ".join(f"{s:6.2f}" for s in shares))
    print()
    print(
        sum(bool(r[4][0]) and not r[2][0] for r in tasks),
        "incomplete requests answered only by the hybrid in the v5 comparison",
    )
    print(
        sum(bool(r[2][0]) and not r[4][0] for r in tasks),
        "incomplete requests answered only by v5 in the hybrid comparison",
    )
    print(
        sum(r[2][0] != r[4][0] for r in misses),
        "differences between selective fallback and v5 output on compact misses",
    )


if __name__ == "__main__":
    report(run())
