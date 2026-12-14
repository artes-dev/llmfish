"""Collect causal v5 traces on hard training examples, never on a test replay."""

import hashlib
import json
import os
import random
import subprocess
from concurrent.futures import ThreadPoolExecutor

import numpy as np

import generator
import teacher
from corpus import ROOT, eligible, scenarios

CACHE = ROOT / ".cache" / "traces"


def hard_examples(replay):
    rng = random.Random(494107)
    manual = sorted(
        {
            cmd
            for cmd, prev, failed in generator.expanded()
            if not prev and not failed and len(cmd) >= 14
        }
    )
    public = [dict(cmd=x) for x in manual]
    simulated = [row for row in scenarios("train", 30, seed=814713) if eligible(row["cmd"])]
    for pool, limit in [(public, 17000), (simulated, 11500)]:
        rng.shuffle(pool)
        seen = set()
        for start in range(0, len(pool), 1024):
            batch = pool[start : start + 1024]
            cases = []
            for row in batch:
                cmd = row["cmd"]
                for pos in [rng.randint(2, len(cmd) - 1), rng.randint(2, len(cmd) - 1)]:
                    cases.append(teacher.prompt(dict(row, line=cmd[:pos])))
            result = subprocess.run(
                [replay, "--mine"],
                input="\n".join(cases),
                text=True,
                capture_output=True,
                check=True,
            )
            outputs = [json.loads(x)[0] for x in result.stdout.splitlines()]
            for i, row in enumerate(batch):
                cmd = row["cmd"]
                if all(
                    json.loads(cases[2 * i + j])["line"] + outputs[2 * i + j] == cmd for j in (0, 1)
                ):
                    continue
                prompt = teacher.prompt(dict(row, line=cmd))
                if prompt not in seen:
                    yield prompt
                    seen.add(prompt)
                if len(seen) == limit:
                    break
            if len(seen) == limit:
                break


def collect(replay, miner):
    teacher.verify()
    CACHE.mkdir(parents=True, exist_ok=True)
    prompts = sorted(hard_examples(miner))
    print(
        len(prompts),
        "hard commands,",
        sum(len(json.loads(r)["line"]) - 1 for r in prompts),
        "prefix targets",
        flush=True,
    )
    manifest = CACHE / "commands.jsonl"
    manifest.write_text("\n".join(prompts) + "\n")
    blocks = [prompts[i : i + 128] for i in range(0, len(prompts), 128)]
    fingerprint = hashlib.sha256(teacher.DIGEST.encode())
    for name in (
        "src/model.rs",
        "src/context.rs",
        "src/lib.rs",
        "examples/replay.rs",
        "Cargo.lock",
    ):
        fingerprint.update((ROOT / name).read_bytes())

    def trace(chunk):
        text = "\n".join(chunk) + "\n"
        digest = fingerprint.copy()
        digest.update(text.encode())
        path = CACHE / (digest.hexdigest() + ".npy")
        if not path.is_file():
            result = subprocess.run(
                [replay, "--trace", teacher.WEIGHTS],
                input=text,
                text=True,
                stdout=subprocess.PIPE,
                check=True,
            )
            parts = []
            for key, line in zip(chunk, result.stdout.splitlines(), strict=True):
                command = json.loads(key)["line"]
                probs = np.array(json.loads(line), dtype=np.uint16)
                if probs.shape != (len(command) + 1, 96) or np.any(
                    abs(probs.sum(1).astype(float) - 65535) > 64
                ):
                    raise ValueError("invalid teacher trace")
                parts.append(probs[2:])
            np.save(path, np.concatenate(parts))
        return path

    cores = sorted(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else []
    workers = max(1, min(5, len(cores) // 4))

    def init():
        if workers > 1:
            with lock:
                slot = ids.pop()
            os.sched_setaffinity(0, cores[slot * 3 : slot * 3 + 3])

    import threading

    lock = threading.Lock()
    ids = list(range(workers))
    with ThreadPoolExecutor(workers, initializer=init) as pool:
        paths = []
        for i, path in enumerate(pool.map(trace, blocks), 1):
            paths.append(path)
            if i % 10 == 0:
                print(f"{i}/{len(blocks)} blocks", flush=True)
    soft = np.concatenate([np.load(path) for path in paths])
    np.save(CACHE / "soft.npy", soft)
    print("stored", soft.shape, flush=True)


if __name__ == "__main__":
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--features", "terllm", "--example", "replay"],
        cwd=ROOT,
        check=True,
    )
    replay = ROOT / "target/release/examples/replay"
    collect(replay, replay)
