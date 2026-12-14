"""Fit the completion policy to exact matches, partial savings and abstentions."""

import json
import math
import random
import re
import struct
import subprocess
from concurrent.futures import ThreadPoolExecutor

import numpy as np
from corpus import ROOT, MODEL, scenarios, eligible
from generator import expanded
from teacher import prompt
from train import leaf
from workflows import projects


def samples():
    rng = random.Random(811746)
    public = sorted({cmd for cmd, prev, failed in expanded() if not prev and not failed})
    rng.shuffle(public)

    def rows():
        for i, cmd in enumerate(public[:42000]):
            if i % 3 == 0:
                cmd = re.sub(
                    r"\b(example|file|path|name|data|user|output|input|sample|test|project)\b",
                    rng.choice(
                        [
                            "log",
                            "server",
                            "document",
                            "value",
                            "new",
                            "tmp",
                            "client",
                            "entry",
                            "database",
                        ]
                    ),
                    cmd,
                )
            yield dict(cmd=cmd)
        # Withhold the program's identity on additional examples to teach
        # transferable option spelling and path component completions.
        for i, cmd in enumerate(public[42000:57000]):
            if " " in cmd:
                yield dict(cmd=f"tool{i:05} " + cmd.split(" ", 1)[1])
        for row in scenarios("train", 24, seed=407091):
            if row["group"] != "error_fix" or rng.random() < 0.32:
                yield row
        yield from projects(41893, 670)
        for i in range(4000):
            name = f"result-{rng.getrandbits(32):08x}.md"
            other = f"result-{rng.getrandbits(32):08x}.md"
            cmd = rng.choice(["cat ", "less ", "wc -l ", "vim ", "bat "]) + name
            if i % 3 == 0:
                yield dict(cmd=cmd, files=[name, other, "docs/"])
            if i % 3 == 1:
                yield dict(cmd=cmd, screen=other + "\n" + name)
            if i % 3 == 2:
                yield dict(cmd=cmd, history=["ls", cmd, cmd.replace(name, other)])

    for row in rows():
        cmd = row["cmd"]
        if not eligible(cmd):
            continue
        for i in sorted(
            {
                rng.randrange(2, len(cmd)),
                len(cmd) if rng.random() < 0.32 else rng.randrange(2, len(cmd)),
            }
        ):
            yield prompt(dict(row, line=cmd[:i])), cmd[i:]


def reward(suffix, want):
    if not want:
        return -1.5
    if not want.startswith(suffix):
        return -0.85
    saved = max(0, len(suffix) - 1) / len(want)
    return (1.0 if suffix == want else 0.47) + 0.34 * saved


def examples():
    subprocess.run(
        ["cargo", "build", "--release", "--example", "replay", "--locked"], cwd=ROOT, check=True
    )

    def batch(rows):
        result = subprocess.run(
            [ROOT / "target/release/examples/replay", "--choices"],
            input="\n".join(row for row, _ in rows),
            check=True,
            text=True,
            stdout=subprocess.PIPE,
        )
        return [
            (want, json.loads(line))
            for (_, want), line in zip(rows, result.stdout.splitlines(), strict=True)
        ]

    x, y, w = [], [], []
    data = list(samples())
    print(len(data), "training cases")
    with ThreadPoolExecutor(max_workers=8) as pool:
        for group in pool.map(batch, [data[i : i + 1024] for i in range(0, len(data), 1024)]):
            for want, choices in group:
                for suffix, features in choices:
                    x.append(features)
                    y.append(reward(suffix, want))
                    w.append(1 / math.sqrt(len(choices)))
    return np.asarray(x, dtype=np.uint8), np.asarray(y), np.asarray(w)


def encode(nodes):
    data = bytearray()
    for i, node in enumerate(nodes):
        if node["is_leaf"]:
            data.extend(leaf(node["value"]))
        else:
            assert node["left"] == i + 1
            data.extend(
                struct.pack(
                    "<BBh", node["feature_idx"], int(node["num_threshold"]), int(node["right"]) - i
                )
            )
    return bytes([len(nodes)]) + data


def fit():
    from sklearn.ensemble import HistGradientBoostingRegressor
    from threadpoolctl import threadpool_limits

    x, y, w = examples()
    print(len(y), "candidates", sum(y > 0), "useful")
    with threadpool_limits(limits=6):
        reg = HistGradientBoostingRegressor(
            max_iter=120,
            learning_rate=0.1,
            max_leaf_nodes=48,
            max_depth=8,
            min_samples_leaf=36,
            early_stopping=False,
            random_state=843,
        )
        reg.fit(x, y, sample_weight=w)
    data = b"\x01" + leaf(reg._baseline_prediction[0, 0])
    for (tree,) in reg._predictors:
        data += encode(tree.nodes)
    (MODEL / "utility.bin").write_bytes(data)
    print(len(data), "bytes")


if __name__ == "__main__":
    fit()
