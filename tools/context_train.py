"""Train the contextual char, stopping-distance and copy heads on CPU."""

import argparse
import importlib.util
import struct
import subprocess
import sys
import time

import numpy as np
from corpus import ROOT

triton = importlib.util.find_spec("triton")
if triton and triton.submodule_search_locations is None:
    sys.modules["triton"] = None
import torch
from torch import nn
from torch.nn.functional import cross_entropy

CACHE = ROOT / ".cache/context"
TRACES = ROOT / ".cache/traces"


def prepare():
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--example", "replay"], cwd=ROOT, check=True
    )
    for name, path in [("gold", CACHE / "gold.jsonl"), ("teacher", TRACES / "commands.jsonl")]:
        with path.open("rb") as src, (CACHE / (name + ".u16")).open("wb") as dest:
            subprocess.run(
                [ROOT / "target/release/examples/replay", "--vectors"],
                stdin=src,
                stdout=dest,
                check=True,
            )


def export(net):
    def matrix(w):
        w = w.detach().numpy()
        step = np.abs(w).max() / 127
        return struct.pack("<f", step) + np.rint(w / step).astype("i1").tobytes()

    data = b"LFC1" + matrix(net[0].weight)
    for layer in net[2::2]:
        data += matrix(layer.weight.T) + layer.bias.detach().numpy().astype("<f4").tobytes()
    path = ROOT / "model/context.bin"
    path.with_suffix(".tmp").write_bytes(data)
    path.with_suffix(".tmp").replace(path)


def train():
    torch.manual_seed(436819)
    torch.set_num_threads(6)

    def rows(name):
        a = np.fromfile(CACHE / (name + ".u16"), dtype="<u2").reshape(-1, 35).astype(np.int32)
        print(
            name,
            len(a),
            "stops",
            np.count_nonzero(a[:, 32] == 0),
            "copies",
            np.count_nonzero(a[:, 34]),
        )
        return torch.from_numpy(a)

    gold = rows("gold")
    hard = rows("teacher")
    soft = torch.from_numpy(np.load(TRACES / "soft.npy").astype(np.float32))
    assert soft.shape == (len(hard), 96) and torch.all((soft.sum(1) - 65535).abs() < 65)
    soft /= soft.sum(1, keepdim=True)

    net = nn.Sequential(
        nn.Embedding(16480, 8),
        nn.Flatten(),
        nn.Linear(256, 160),
        nn.ReLU(),
        nn.Linear(160, 128),
        nn.ReLU(),
        nn.Linear(128, 111),
    )
    optimizer = torch.optim.AdamW(net.parameters(), lr=0.005, fused=True)
    for epoch, rate in enumerate([0.005, 0.003, 0.0025, 0.002, 0.0015, 0.001, 0.0006, 0.0003]):
        start = time.monotonic()
        optimizer.param_groups[0]["lr"] = rate
        count = len(gold) if not epoch else 6000000
        indices = torch.randperm(len(gold))[:count]
        # Mix one hard example per four ordinary examples. Cycle over the entire teacher set.
        batches = indices.split(8192)
        order = torch.cat(
            [torch.randperm(len(hard)) for _ in range(1 + len(batches) * 2048 // len(hard))]
        )
        total = 0
        for i, idx in enumerate(batches):
            hard_idx = order[i * 2048 : (i + 1) * 2048]
            batch = torch.cat((gold.index_select(0, idx), hard.index_select(0, hard_idx)))
            y = batch[:, 32:].long()
            next_char, length, source = net(batch[:, :32]).split([96, 8, 7], 1)
            loss = (
                cross_entropy(next_char, y[:, 0])
                + 0.32 * cross_entropy(length, y[:, 1])
                + 0.45 * cross_entropy(source, y[:, 2])
            )
            loss += 0.14 * cross_entropy(next_char[len(idx) :], soft.index_select(0, hard_idx))
            optimizer.zero_grad(set_to_none=True)
            loss.backward()
            optimizer.step()
            total += loss.item()
            if i % 500 == 499:
                print(
                    epoch + 1, i + 1, round(time.monotonic() - start, 1), round(total / (i + 1), 4)
                )
        export(net)
        print(
            "epoch",
            epoch + 1,
            "loss",
            round(total / len(batches), 4),
            "seconds",
            round(time.monotonic() - start, 1),
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--reuse", action="store_true", help="reuse prepared Rust input vectors")
    if not parser.parse_args().reuse:
        prepare()
    train()
