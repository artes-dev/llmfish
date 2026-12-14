"""Produce local sequence and next-character supervision with the pinned terllm v5 GGUF."""

import hashlib
import json
import os
import re
import subprocess
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor

from corpus import MODEL, ROOT
from lexicon import head

DIGEST, FILENAME = (MODEL / "teacher.sha256").read_text().split()
WEIGHTS = ROOT / FILENAME


def verify():
    if not WEIGHTS.is_file() or hashlib.sha256(WEIGHTS.read_bytes()).hexdigest() != DIGEST:
        raise ValueError("Missing or incorrect terllm v5 GGUF. Run ./setup.sh --terllm")


def prompt(row):
    # Neither untyped suffixes nor the simulator's scenario class are available at inference.
    return json.dumps({k: v for k, v in row.items() if k not in ("cmd", "group")}, sort_keys=True)


def selected(row):
    # Keep every simulated session and a fixed sample of the larger auxiliary corpus.
    key = prompt(row)
    return "group" in row or int(hashlib.sha256(key.encode()).hexdigest(), 16) % 12 == 0


def labels(rows, *, soft=False):
    verify()
    inputs = sorted({prompt(row) for row in rows if soft or selected(row)})
    subprocess.run(
        ["cargo", "build", "--locked", "--release", "--features", "terllm", "--example", "replay"],
        cwd=ROOT,
        check=True,
    )
    # Cache only synthetic/public inputs by digest. Invalidate on changes to preprocessing
    # or generation, but allow the compact features and scorer to change independently.
    mode = "--distribution" if soft else "--teacher"
    digest = hashlib.sha256((DIGEST + mode).encode())
    for name in (
        "src/context.rs",
        "src/model.rs",
        "src/lib.rs",
        "examples/replay.rs",
        "Cargo.lock",
    ):
        digest.update((ROOT / name).read_bytes())
    cache = ROOT / ".cache" / "teacher" / digest.hexdigest()
    cache.mkdir(exist_ok=True, parents=True)

    def batch(chunk):
        data = "\n".join(chunk) + "\n"
        path = cache / (hashlib.sha256(data.encode()).hexdigest() + ".json")
        if path.exists():
            predictions = json.loads(path.read_text())
        else:
            result = subprocess.run(
                [ROOT / "target/release/examples/replay", mode, WEIGHTS],
                input=data,
                text=True,
                stdout=subprocess.PIPE,
                check=True,
            )
            predictions = [json.loads(line) for line in result.stdout.splitlines()]
            if len(predictions) != len(chunk):
                raise ValueError("Incomplete teacher predictions")
            path.with_suffix(".tmp").write_text(json.dumps(predictions))
            path.with_suffix(".tmp").replace(path)
        return dict(zip(chunk, predictions, strict=True))

    outputs = {}
    workers = max(1, min(4, (os.cpu_count() or 1) // 8))
    print(f"terllm v5: {len(inputs)} distinct training inputs, {workers} workers", flush=True)
    with ThreadPoolExecutor(workers) as pool:
        chunks = (inputs[i : i + 256] for i in range(0, len(inputs), 256))
        for result in pool.map(batch, chunks):
            outputs.update(result)
            if len(outputs) % 1024 == 0 or len(outputs) == len(inputs):
                print(f"  {len(outputs)}/{len(inputs)}", flush=True)
    return outputs


def write_priors(outputs, vocabulary):
    # Distill the teacher's choice of syntax after a previous command.
    # Store counts only for known words. Never add arbitrary generated operands.
    votes = defaultdict(Counter)
    extensions = defaultdict(Counter)
    for key, suffix in outputs.items():
        if not suffix:
            continue
        row = json.loads(key)
        # Only learn short, commonly repeated file endings. Discard the stem.
        text = row["line"] + suffix
        if match := re.search(r"[^ ./]\.([a-z]{2,6})$", text):
            ext = match[1]
            for i in range(1, len(ext)):
                extensions[ext[:i]][ext[i:]] += 1
        if not row.get("history"):
            continue
        prev = head(row["history"][0])
        if prev in vocabulary and text in vocabulary:
            votes[prev][text] += 1
    with (MODEL / "endings.tsv").open("w") as out:
        for prefix, endings in sorted(extensions.items()):
            tail, count = endings.most_common(1)[0]
            if count >= 12 and count / endings.total() >= 0.85:
                print(prefix, tail, sep="\t", file=out)
    with (MODEL / "teacher.tsv").open("w") as out:
        for prev, choices in sorted(votes.items()):
            for text, n in sorted(choices.items()):
                score = round(100 * n / (choices.total() + 4))
                if n >= 3 and score > 0:
                    print(prev, text, score, sep="\t", file=out)
    print(f"{sum(map(bool, outputs.values()))} nonempty v5 labels")
