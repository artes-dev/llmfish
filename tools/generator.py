"""Train the local next-character network using only public and synthetic examples."""

import random
import json

import lexicon
import teacher
from corpus import MODEL, eligible, scenarios


def soft_inputs():
    rng = random.Random(42187)
    seen = set()
    # Sample across workflow types. Reserve a quarter for command syntax alone.
    for rows, limit in [
        (list(scenarios("train", 24, seed=921754)), 24000),
        ([dict(cmd=cmd) for cmd in sorted(set(lexicon.manual()))], 8000),
    ]:
        rng.shuffle(rows)
        count = 0
        for row in rows:
            cmd = row["cmd"]
            if not eligible(cmd):
                continue
            prefix = dict(row, line=cmd[: rng.randint(2, len(cmd))])
            key = teacher.prompt(prefix)
            if key not in seen:
                yield prefix
                seen.add(key)
                count += 1
                if count == limit:
                    break


def posteriors():
    return teacher.labels(soft_inputs(), soft=True)


def expanded():
    """Expand public CLI examples, including options and operands beyond command heads."""
    import re

    rng = random.Random(3263)
    files = [
        "file.txt",
        "README.md",
        "example.txt",
        "config.yaml",
        "data.csv",
        "main.py",
        "input.txt",
        "file",
        "output.log",
        "notes.md",
        "test.json",
        "archive.tar.gz",
    ]
    folders = ["src", "docs", "tests", "build", "bin", "lib", "project", "data", "tmp", "scripts"]
    words = [
        "example",
        "test",
        "server",
        "sample",
        "app",
        "user",
        "data",
        "main",
        "client",
        "config",
    ]

    def substitute(match):
        key = match[1].strip("[]")
        if "|" in key:
            return rng.choice(key.split("|"))
        if "path/to/" in key:
            name = rng.choice(folders if "directory" in key else files)
            return rng.choice(["", "./", rng.choice(folders) + "/", "path/to/"]) + name
        if key in (
            "name",
            "string",
            "pattern",
            "filename",
            "directory",
            "file",
            "branch",
            "package",
            "text",
        ):
            return rng.choice(words + [key, key])
        return key

    for title, line in lexicon.examples():
        if not line.startswith(title[0] + " "):
            continue
        unique = set()
        for _ in range(6):
            cmd = re.sub(r"\{\{([^{}]+)\}\}", substitute, line)
            if (
                cmd not in unique
                and eligible(cmd)
                and re.fullmatch(r"[A-Za-z0-9_+. /:=@~-]+", cmd)
                and not lexicon.BLOCK.intersection(cmd.split())
            ):
                yield cmd, "", False
                unique.add(cmd)
    for text in sorted(set(lexicon.manual())):
        if eligible(text):
            yield text, "", False

    # Supplement rare workflows with concrete names. Vary both prior command and argument.
    for _ in range(5000):
        root = rng.choice(folders)
        name = rng.choice(words) + str(rng.randrange(1000))
        path = rng.choice([root + "/", root + "/" + rng.choice(folders) + "/", ""])
        dest = (
            path
            + name
            + rng.choice([".txt", ".md", ".py", ".sh", ".json", ".log", ".csv", ".yaml"])
        )
        yield "cat " + dest, "touch " + dest, False
        yield "cd " + root + "/" + name, "mkdir -p " + root + "/" + name, False
        yield "git add " + dest, "git status", False
        branch = rng.choice(["feature/", "fix/", "release/"]) + name
        yield "git push -u origin " + branch, "git switch -c " + branch, False
        yield rng.choice(
            ["tail -f ", "head -n 5 ", "less ", "vim ", "wc -l "]
        ) + dest, "ls " + root, False
        yield rng.choice(["mv ", "cp "]) + dest + " " + root + "/", "mkdir " + root, False
    for row in scenarios("train", 38, seed=87031):
        if eligible(row["cmd"]):
            yield row["cmd"], (row["history"] or [""])[0], bool(row["status"])

    for line in (MODEL / "priors.txt").read_text().splitlines():
        if line and not line.startswith("#"):
            n, text = line.split(" ", 1)
            for _ in range(int(n) // 4 + 1):
                yield text, "", False


def bucket(word):
    value = 0
    for c in word.encode():
        value = (value * 131 + c) & 4095
    return value


def vector(line, prev, failed):
    # Keep these indices identical to src/compact/generator.rs.
    before, _, word = line.rpartition(" ")
    chars = [ord(c) - 31 for c in line[-16:]]
    previous = ("!" if failed else "") + " ".join(prev.split()[:2])
    return (
        [0] * (16 - len(chars))
        + chars
        + [
            bucket(line.partition(" ")[0]),
            bucket(previous),
            bucket(word[:4]),
            bucket(before.rpartition(" ")[2]),
        ]
    )


def dataset():
    import numpy as np

    # Row layout is 16 characters, four context hashes, next character.
    data = np.empty((6000000, 21), dtype=np.int16)
    count = 0
    commands = set()
    for cmd, prev, failed in expanded():
        commands.add(cmd)
        if not cmd.isascii() or not cmd.isprintable():
            raise ValueError("Invalid training line")
        for i in range(2, len(cmd) + 1):
            data[count] = vector(cmd[:i], prev, failed) + [ord(cmd[i]) - 31 if i < len(cmd) else 0]
            count += 1
    print(
        f"{len(commands):,} distinct commands, {count:,} prefix examples including stops",
        flush=True,
    )
    return data[:count]


def network():
    import torch
    from torch import nn

    class Predictor(nn.Module):
        def __init__(self):
            super().__init__()
            self.characters = nn.Embedding(96, 12)
            self.context = nn.ModuleList([nn.Embedding(4096, 16) for _ in range(4)])
            self.layers = nn.Sequential(
                nn.Linear(256, 256), nn.ReLU(), nn.Linear(256, 128), nn.ReLU(), nn.Linear(128, 96)
            )

        def forward(self, x):
            features = [self.characters(x[:, :16]).flatten(1)]
            features.extend(layer(x[:, i]) for i, layer in enumerate(self.context, 16))
            return self.layers(torch.cat(features, 1))

    return Predictor()


def export(model):
    import numpy as np

    # Signed 8-bit weights with one symmetric scale per matrix. Store transposed
    # dense weights so the CPU can add contiguous rows without gather operations.
    data = bytearray(b"LFG1")
    for name, p in model.named_parameters():
        a = p.detach().numpy()
        if a.ndim == 1:
            data.extend(a.astype("<f4").tobytes())
        else:
            if name.startswith("layers."):
                a = a.T
            scale = np.max(np.abs(a)) / 127
            data.extend(np.float32(scale).astype("<f4").tobytes())
            data.extend(np.rint(a / scale).clip(-127, 127).astype("i1").tobytes())
    path = MODEL / "generator.bin"
    path.with_suffix(".tmp").write_bytes(data)
    path.with_suffix(".tmp").replace(path)


def train():
    import time
    import sys
    import importlib.util

    # Some Linux systems have an unrelated native triton.so. It shadows
    # PyTorch's optional Triton package even for this CPU-only training job.
    triton = importlib.util.find_spec("triton")
    if triton and triton.submodule_search_locations is None:
        sys.modules["triton"] = None
    import torch

    teacher.verify()
    torch.manual_seed(3861)
    torch.set_num_threads(6)
    model = network()
    data = torch.tensor(dataset(), dtype=torch.int32)
    optimizer = torch.optim.AdamW(model.parameters(), lr=0.004, fused=True)
    for epoch in range(14):
        if epoch == 8:
            soft = posteriors()
            queries = []
            for key in soft:
                row = json.loads(key)
                queries.append(
                    vector(row["line"], (row.get("history") or [""])[0], row.get("status", 0))
                )
            inputs = torch.tensor(queries, dtype=torch.int32)
            targets = torch.tensor(list(soft.values()))
            assert torch.isfinite(targets).all() and torch.allclose(
                targets.sum(1), torch.ones(len(targets)), atol=1e-5
            )
        start = time.monotonic()
        total = 0.0
        optimizer.param_groups[0]["lr"] = (
            0.004 if epoch < 5 else 0.002 if epoch < 9 else 0.001 if epoch < 12 else 0.0004
        )
        indices = torch.randperm(len(data))
        for group in indices.split(4096):
            batch = data.index_select(0, group)
            optimizer.zero_grad(set_to_none=True)
            loss = torch.nn.functional.cross_entropy(model(batch), batch[:, 20].long())
            if epoch >= 8:
                sample = torch.randint(len(inputs), (512,))
                predicted = model(inputs.index_select(0, sample))
                soft_loss = torch.nn.functional.cross_entropy(
                    predicted, targets.index_select(0, sample)
                )
                loss = 0.8 * loss + 0.2 * soft_loss
            loss.backward()
            optimizer.step()
            total += loss.item() * len(group)
        print(
            f"epoch {epoch+1}: loss {total/len(data):.4f}, {time.monotonic()-start:.1f} s",
            flush=True,
        )
        if epoch == 13:
            export(model)


if __name__ == "__main__":
    train()
