"""Calibrate the additional evidence with synthetic inputs, never live shell data."""

import json
import random
import subprocess

from corpus import ROOT, MODEL
from train import encode, leaf

REPLAY = ROOT / "target/release/examples/replay"


def build():
    subprocess.run(
        ["cargo", "build", "--locked", "--release", "--example", "replay"], cwd=ROOT, check=True
    )


def replay(rows, mode):
    # Strip the label and benchmark metadata, including from the feature export.
    prompts = "\n".join(
        json.dumps({k: v for k, v in row.items() if k not in ("cmd", "group")}) for row in rows
    )
    data = subprocess.run(
        [REPLAY, *mode], input=prompts, text=True, check=True, stdout=subprocess.PIPE
    )
    return list(map(json.loads, data.stdout.splitlines()))


def evidence(rng, index, names):
    a, b = names
    variants = [
        ("npm run ", dict(manifests={"package.json": json.dumps({"scripts": {a: "x", b: "y"}})})),
        (
            "npm ls ",
            dict(manifests={"package.json": json.dumps({"dependencies": {a: "1", b: "2"}})}),
        ),
        ("cargo tree -p ", dict(manifests={"Cargo.toml": f'[dependencies]\n{a}="1"\n{b}="2"'})),
        ("cargo test --features ", dict(manifests={"Cargo.toml": f"[features]\n{a}=[]\n{b}=[]"})),
        (
            "cargo run --bin ",
            dict(manifests={"Cargo.toml": f'[[bin]]\nname="{a}"\n[[bin]]\nname="{b}"'}),
        ),
        ("make ", dict(manifests={"Makefile": f"{a}:\n{b}:"})),
        ("uv run ", dict(manifests={"pyproject.toml": f'[project.scripts]\n{a}="x"\n{b}="y"'})),
        ("pip show ", dict(manifests={"requirements.txt": f"{a}==1\n{b}>=2"})),
        ("go list -m ", dict(manifests={"go.mod": f"require {a} v1\nrequire {b} v2"})),
        ("git push origin ", dict(current=[a])),
        (rng.choice(["git switch ", "git checkout ", "git merge "]), dict(branches=names)),
        ("git diff -- ", dict(modified=names)),
        ("cat ", dict(screen=f"{a}:12:3\n{b}:9:5", status=1)),
        ("systemctl status ", dict(screen=f"{a}\n{b}")),
        ("docker logs ", dict(screen=f"ab12cd app {a}\nfe1234 app {b}", history=["docker ps"])),
        (
            "kubectl describe pod ",
            dict(screen=f"{a} Running\n{b} Running", history=["kubectl get pods"]),
        ),
        ("less ", dict(nested=names)),
        ("cd ", dict(dirs=names)),
        ("report ", dict(older=[f"report {a}", f"report {b}"])),
    ]
    return variants[index]


def cases():
    rng = random.Random(818191)
    for i in range(30400):
        k = i % 19
        key = rng.choice(["bench", "fixture", "batch", "trial", "runner", "sweep", "compile"])
        other = rng.choice(["verify", "spec", "convert", "demo", "prepare", "sync"])
        if rng.random() < 0.35:
            other = key
        tail = {11: ".rs", 12: ".py", 13: ".service", 16: ".txt"}.get(k, "")
        parent = {10: "fix/", 16: "data/", 17: "lib/"}.get(k, "")
        a = parent + key + f"-{rng.getrandbits(24):06x}" + tail
        b = parent + other + f"-{rng.getrandbits(24):06x}" + tail
        base, ctx = evidence(rng, k, [a, b])
        cut = rng.randint(1, len(a) - 1)
        # Include other plausible targets, completed commands and ambiguous matches.
        p = rng.random()
        if p < 0.07:
            target = a[:cut]
        elif p < 0.16:
            target = a[:cut] + rng.choice(["tmp", "test", "new"])
        else:
            target = a
        yield dict(ctx, line=base + a[:cut], cmd=base + target)


def fit():
    from sklearn.ensemble import GradientBoostingRegressor

    build()
    rows = list(cases())
    samples = replay(rows, ["--sources"])
    x = []
    y = []
    for row, options in zip(rows, samples, strict=True):
        for suffix, features in options:
            x.append(features)
            y.append(float(row["line"] + suffix == row["cmd"]))
    reg = GradientBoostingRegressor(
        n_estimators=48, max_depth=4, min_samples_leaf=64, learning_rate=0.1, random_state=84
    )
    reg.fit(x, y)
    with (MODEL / "source.bin").open("wb") as out:
        out.write(bytes([1]) + leaf(reg.init_.constant_[0, 0]))
        for (tree,) in reg.estimators_:
            out.write(bytes([tree.tree_.node_count]) + encode(tree.tree_, 0, reg.learning_rate))
    print(
        len(rows),
        "prefixes,",
        len(y),
        "candidates,",
        int(sum(y)),
        "exact,",
        len(set(f[0] for f in x)),
        "sources",
    )


if __name__ == "__main__":
    fit()
