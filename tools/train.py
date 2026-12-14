"""Regenerate the lexical tables and tree ranker from public and synthetic examples."""

import json
import random
import struct
import subprocess

import lexicon
import teacher
from corpus import MODEL, ROOT, eligible, scenarios


def training_rows(simulated, syntax, common):
    rng = random.Random(83709)
    for row in simulated:
        if row["group"] != "error_fix" or rng.random() < 0.20:
            yield row
    for cmd in rng.sample(syntax, min(len(syntax), 12500)) + common * 5:
        yield dict(cmd=cmd, history=rng.choices(common, k=rng.randrange(5)))
    for i in range(2500):
        cmd = rng.choice(["sync-job", "trace", "rebuild", "backup", "verify"])
        full = f"{cmd} --output build-{rng.getrandbits(20):x}/diagnostics.log"
        previous = [cmd + " -h", cmd + " --quiet", cmd + " --list"]
        rng.shuffle(previous)
        yield dict(cmd=full, history=rng.choices(common, k=rng.randrange(3)) + [full, *previous])
    for _ in range(800):
        folder = f"dir-{rng.getrandbits(24):x}"
        name = f"item-{rng.getrandbits(24):x}"
        yield dict(
            cmd=f"ls {folder}/{name}",
            history=[f"ls {folder}"],
            files=[folder + "/"],
            screen=f"{name}  index.txt",
        )
        yield dict(cmd=f"git push -u origin {name}", history=[f"git switch -c {name}"])
        yield dict(
            cmd=f"cat {name}.txt", history=[f"touch {name}.txt"], files=["readme.md", name + ".txt"]
        )
    # Teach the scorer when to trust and when to ignore contextual copies.
    for i in range(8000):
        stem = f"sample_{rng.randrange(10**7)}"
        name = stem + rng.choice([".py", ".md", ".json", ".sh", ".log", ".js"])
        alt = stem + ".old"
        cmd = rng.choice(["cat", "node", "sh", "python", "nano", "sed", "file", "tail -f", "ls"])
        full = f"{cmd} {name}"
        history = rng.choices(common, k=rng.randrange(5))
        match i % 5:
            case 0:
                yield dict(cmd=full, screen=f"result: {name}\n{alt}", history=history)
            case 1:
                yield dict(cmd=full, history=[f"touch {name}"] + history)
            case 2:
                yield dict(cmd=full, files=[alt, name, "docs/"], history=history)
            case 3:
                yield dict(cmd=full, history=history + [full, cmd + " " + alt])
            case _:
                yield dict(
                    cmd=rng.choice(common), history=[full] + history, screen=alt, files=[name]
                )


def prefixes(rows):
    rng = random.Random(123)

    for row in rows:
        row = row.copy()
        cmd = row.pop("cmd")
        if not eligible(cmd):
            continue
        for pos in sorted({rng.randrange(2, len(cmd)), rng.randrange(2, len(cmd) + 1)}):
            yield dict(row, line=cmd[:pos]), cmd[pos:]


def utility(suffix, target):
    return 1.0 if suffix == target else 0.60 if target.startswith(suffix) else 0.0


def target_score(suffix, target, prediction):
    gold = utility(suffix, target)
    if prediction is None:
        return gold
    return 0.65 * gold + 0.35 * utility(suffix, prediction)


def examples():
    teacher.verify()
    simulated = list(scenarios("train", 12))
    syntax, common, mass = lexicon.build(simulated)
    samples = list(prefixes(training_rows(simulated, syntax, common)))
    rows = [teacher.prompt(row) for row, _ in samples]
    # The teacher and feature extraction don't consult the ensemble during bootstrap.
    for name in ("ranker.bin", "teacher.tsv", "endings.tsv"):
        (MODEL / name).touch(exist_ok=True)
    predictions = teacher.labels(row for row, _ in samples)
    teacher.write_priors(predictions, mass)
    subprocess.run(
        ["cargo", "build", "--locked", "--release", "--example", "replay"], cwd=ROOT, check=True
    )
    result = subprocess.run(
        [ROOT / "target/release/examples/replay", "--features"],
        input="\n".join(rows),
        text=True,
        stdout=subprocess.PIPE,
        check=True,
    )
    x, y, weights = [], [], []
    labeled = supported = 0
    for line, key, (_, target) in zip(result.stdout.splitlines(), rows, samples, strict=True):
        prediction = predictions.get(key)
        options = json.loads(line)
        if prediction is not None:
            labeled += 1
            supported += any(suffix == prediction for suffix, _ in options)
        for suffix, features in options:
            x.append(features)
            y.append(target_score(suffix, target, prediction))
            weights.append((1.6 if prediction is not None else 1.0) / len(options) ** 0.5)
    print(f"{len(rows)} training prefixes, {len(x)} candidates")
    print(f"{labeled} v5-labeled prefixes, {supported} with the exact v5 suggestion available")
    return x, y, weights


def leaf(value):
    return struct.pack("<BBh", 255, 0, round(value * 10000))


def encode(tree, index, rate):
    left = tree.children_left[index]
    if left == -1:
        return leaf(rate * tree.value[index, 0, 0])
    right = tree.children_right[index]
    return (
        struct.pack("<BBh", tree.feature[index], int(tree.threshold[index]), right - index)
        + encode(tree, left, rate)
        + encode(tree, right, rate)
    )


def train():
    from sklearn.ensemble import GradientBoostingRegressor

    x, y, weights = examples()
    reg = GradientBoostingRegressor(
        n_estimators=80, max_depth=5, min_samples_leaf=16, learning_rate=0.12, random_state=0
    )
    reg.fit(x, y, sample_weight=weights)
    with (MODEL / "ranker.bin").open("wb") as out:
        out.write(bytes([1]) + leaf(reg.init_.constant_[0, 0]))
        for (estimator,) in reg.estimators_:
            tree = estimator.tree_
            out.write(bytes([tree.node_count]) + encode(tree, 0, reg.learning_rate))


if __name__ == "__main__":
    train()
