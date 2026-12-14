"""Isolate each source on controlled probes and compare unchanged held-out tasks."""

import json
import random
from collections import defaultdict

from corpus import benchmark, eligible, scenarios
from source_train import build, replay


def probes():
    # One source per case. Some targets have a competitor or are absent.
    # All names are generated independently of the training generator.
    rng = random.Random(915302)
    for i in range(200):
        name = rng.choice(["cerulean", "marble", "orchid", "sequoia", "glacier", "canary"])
        token = name + "-" + str(rng.randrange(2000, 9999))
        other = name + "-alt" if i % 10 in (7, 8) else "alt-" + str(i)
        # Eight in ten have the requested name among the extra evidence.
        target = token if i % 10 < 8 else name + "-alternative"
        cut = name[: rng.randint(2, len(name))]

        def example(group, base, operand, start, **data):
            return dict(group=group, cmd=base + operand, line=base + start, **data)

        yield example(
            "history",
            "review --format csv ",
            target + ".csv",
            cut,
            older=[f"review --format csv {x}.csv" for x in (other, token)],
            history=["ls", "pwd"],
        )
        yield example(
            "project",
            "npm run ",
            target + ":qa",
            cut,
            manifests={
                "package.json": json.dumps(
                    {"scripts": {x + ":qa": "unused" for x in (token, other)}}
                )
            },
            files=["package.json"],
        )
        yield example(
            "git",
            "git switch ",
            "topic/" + target,
            "topic/" + cut,
            branches=["topic/" + x for x in (other, token)],
        )
        yield example(
            "screen",
            "less ",
            "app/" + target + ".cc",
            "app/" + cut,
            screen=f"app/{token}.cc:17:2: warning\napp/{other}.cc:8:5: error",
            history=["make"],
            status=1,
        )
        yield example(
            "paths",
            "cat ",
            "design/ink/" + target + ".svg",
            "design/ink/" + cut,
            files=["design/"],
            nested=["design/ink/" + x + ".svg" for x in (token, other)],
        )
        prior = ["cargo fmt", "git status"]
        a, b = "cargo test --lib", "cargo test --tests"
        if i % 2:
            a, b = b, a
        sequences = [[prior[0], prior[1], a]] * 2 + [["cargo check", prior[1], b]] * 3
        yield dict(
            group="workflow",
            line="cargo test --",
            cmd=a if i % 10 < 7 else b,
            observations=sequences,
            history=prior[::-1],
        )


def history_stress(rows):
    # Same history-noise controls as the earlier context-length experiment.
    bank = sorted({r["cmd"] for r in scenarios("dev", 5, seed=97384) if eligible(r["cmd"])})
    rng = random.Random(389074)
    for row in rows:
        if row["group"] in ("stop", "files", "screen", "repeat", "cheats"):
            continue
        commands = row["history"] + rng.sample(bank, 64 - len(row["history"]))
        yield dict(row, group="noise", history=commands[:20], older=commands[20:])
    for row in rows:
        if row["group"] == "repeat":
            first, repeat, last = row["history"]
            commands = [first, *rng.sample(bank, 30), repeat, last, *rng.sample(bank, 31)]
            yield dict(row, group="repeat_at_32", history=commands[:20], older=commands[20:])


def large_history():
    # Fresh seeds and a different bank of commands from unrelated sessions.
    bank = sorted({r["cmd"] for r in scenarios("train", 8, seed=144379) if eligible(r["cmd"])})
    rng = random.Random(414587)
    for seed in (731891, 841555, 219122):
        for row in benchmark("test", seed):
            if row["group"] in ("files", "screen", "repeat", "cheats"):
                continue
            history = row.get("history", [])
            commands = history + rng.sample(bank, 1000 - len(history))
            group = "complete" if row["group"] == "stop" else "workflows"
            yield dict(row, group=group, history=commands[:20], older=commands[20:])


def report(rows):
    old = replay(rows, ["--without-sources"])
    new = replay(rows, ["--enriched"])
    groups = defaultdict(list)
    for row, (s1, t1), (s2, t2) in zip(rows, old, new, strict=True):
        groups[row["group"]].append((row["cmd"][len(row["line"]) :], s1, s2, t1, t2))

    def stats(group, cases):
        print(group, len(cases), end=" ")
        for j in (1, 2):
            shown = sum(bool(c[j]) for c in cases)
            useful = sum(bool(c[j]) and c[0].startswith(c[j]) for c in cases)
            exact = sum(c[0] == c[j] for c in cases)
            times = sorted(c[j + 2] for c in cases)
            print(
                f"| {shown:4d} {useful:4d} {exact:4d} {shown-useful:4d} {times[(95*len(times)-1)//100]/1000:6.2f}",
                end="" if j == 2 else " ",
            )
        print()

    print(
        "Group N | baseline shown useful exact wrong p95(us) | enriched shown useful exact wrong p95(us)"
    )
    for name, cases in groups.items():
        stats(name, cases)
    if "stop" in groups:
        stats(
            "incomplete", [case for key, cases in groups.items() if key != "stop" for case in cases]
        )
    elif "workflow" in groups:
        stats("targeted", [case for cases in groups.values() for case in cases])


if __name__ == "__main__":
    build()
    print(
        "Synthetic probes, one extra source per group. Workflows compare one and two predecessors."
    )
    report(list(probes()))
    print("Original replays, 47471 / 94823 / 108577. Only existing fields available.")
    original = [r for seed in (47471, 94823, 108577) for r in benchmark("test", seed)]
    report(original)
    print("History controls. Both sides see the same 20 recent commands. Enriched sees 44 older.")
    report(list(history_stress(original)))
    print("Unrelated 1,000-command histories, 731891 / 841555 / 219122. Enriched sees 980 older.")
    report(list(large_history()))
