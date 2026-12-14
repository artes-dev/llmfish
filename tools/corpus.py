"""Pinned public inputs. Used for training and evaluation only, never at runtime."""

import hashlib
import random
import re
import sys
import tarfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CACHE = ROOT / ".cache/bench"
MODEL = ROOT / "model"


def fetch(name, url, sha):
    path = CACHE / name
    if not path.is_file():
        with urllib.request.urlopen(url, timeout=60) as stream:
            data = stream.read()
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    if hashlib.sha256(path.read_bytes()).hexdigest() != sha:
        raise ValueError(f"Bad digest for {path}")
    return path


def simulator():
    # The v0.3.0 simulator needs an error text table first shipped in v0.4.0.
    archive = fetch(
        "term.tar.gz",
        "https://codeload.github.com/partum55/terllm/tar.gz/f3ef93b98bf8fb7aaab920c95f5a5f1d130fb62f",
        "972293af92e2030b628eb0b4e5263a3d8979ecf07f37627f74cb468dc2383e8b",
    )
    root = CACHE / "terllm"
    with tarfile.open(archive) as tar:
        for entry in tar:
            path = entry.name.partition("/")[2]
            if entry.isfile() and path.startswith("datagen/"):
                entry.name = path
                tar.extract(entry, root, filter="data")
    fetch(
        "terllm/data/harvest/errors.json",
        "https://raw.githubusercontent.com/partum55/terllm/192ba99ebea75aef95f7100288e6bf9d97f11155/data/harvest/errors.json",
        "13f17602ee05979dce2b40ae07ac1acc39547ef2d7d113fba9b52aef6eb644fc",
    )
    sys.path.insert(0, str(root / "datagen"))
    import sessions

    return sessions


def scenarios(split, repeats, seed=None):
    sessions = simulator()
    for name, spec in sorted(sessions.load_templates().items()):
        # Hold out whole templates, including all their seeds. The test split
        # also includes the upstream generator's 5% validation templates.
        bucket = int.from_bytes(hashlib.blake2b(name.encode(), digest_size=4).digest(), "big") % 10
        part = "test" if bucket in (0, 5) else "dev" if bucket == 1 else "train"
        if part != split:
            continue
        for n in range(repeats):
            # Default replay preserves the original cuts. A fresh replay
            # varies simulator names independently for each template.
            start = (
                31415926 if seed is None else random.Random(f"{seed}/{name}").randrange(100000000)
            )
            record, _ = sessions.make(spec, start + n)
            if not record:
                continue
            history, status, screen = [], 0, ""
            for step in record["steps"]:
                cwd = step["cwd"]
                if step["target"] and step["exit"] == 0:
                    # Only current-directory names, never the simulator's view
                    # of paths referenced by the future command.
                    listing = step["fs"].get(cwd, step["ls"])
                    yield dict(
                        group=spec["class"],
                        cmd=step["cmd"],
                        cwd=cwd,
                        files=[x.removesuffix("*") for x in listing],
                        history=history[:20],
                        status=status,
                        screen=screen,
                    )
                history.insert(0, step["cmd"])
                status = step["exit"]
                screen = step["stderr"] if status else step["stdout"]


def cheats():
    archive = fetch(
        "cheats.tar.gz",
        "https://codeload.github.com/cheat/cheatsheets/tar.gz/36bdb99dcfadde210503d8c2dcf94b34ee950e1d",
        "172a3fc8c78056798485344ad501005c2d47b11e1b022b7f099942c453cfa451",
    )
    with tarfile.open(archive) as tar:
        for entry in tar:
            name = entry.name.partition("/")[2]
            if not entry.isfile() or "/" in name:
                continue
            for line in tar.extractfile(entry).read().decode().splitlines():
                if line.startswith(name + " ") and re.fullmatch(r"[\w ./+@:=~-]+", line, re.ASCII):
                    yield dict(group="cheats", cmd=line.strip())


def eligible(cmd):
    return (
        3 <= len(cmd) <= 160
        and cmd.isascii()
        and cmd.isprintable()
        and cmd == cmd.strip()
        and not re.search(
            r"password|passwd|secret|token|api[_-]?key|authorization|bearer |private key|sk-|ghp_|github_pat_|akia|://",
            cmd,
            re.I,
        )
    )


def benchmark(split="test", seed=None):
    rng = random.Random(7189 if seed is None else seed)
    groups = {}
    for sample in scenarios(split, 6, seed):
        groups.setdefault(sample["group"], []).append(sample)
    if split == "test":
        groups["cheats"] = list(cheats())
    for name, samples in groups.items():
        rng.shuffle(samples)
        seen = set()
        for sample in samples:
            cmd = sample["cmd"]
            if not eligible(cmd) or cmd in seen:
                continue
            seen.add(cmd)
            yield dict(sample, line=cmd[: rng.randrange(2, len(cmd))])
            if len(seen) == (600 if name == "cheats" else 150):
                break
    if seed is None:
        rng = random.Random(4729 if split == "test" else 3752)
    # Independent synthetic copy probes. Neither files nor history expose
    # the screen-only targets. Include distractors and completed commands.
    for i in range(80):
        stem = f"report-{rng.getrandbits(32):08x}"
        doc, other = stem + ".csv", f"report-{rng.getrandbits(32):08x}.csv"
        tool = rng.choice(["cat", "bat", "less", "vim", "wc -l"])
        cmd = f"{tool} {doc}"
        line = cmd[: -rng.randint(2, 10)]
        yield dict(group="files", cmd=cmd, line=line, files=[other, doc, "reports/"])
        yield dict(group="screen", cmd=cmd, line=line, screen=f"{other}\n{doc}")
        repeat = f"review --format csv {doc}"
        yield dict(
            group="repeat",
            cmd=repeat,
            line=repeat[: rng.randint(3, 22)],
            history=["ls", repeat, "review --help"],
        )
        yield dict(group="stop", cmd=cmd, line=cmd, files=[doc, other])
    # Also probe natural stopping points on complete commands with flags,
    # subcommands, working directories and recent history.
    completed = [row for group in groups.values() for row in group if eligible(row["cmd"])]
    for row in rng.sample(completed, min(len(completed), 160)):
        yield dict(row, group="stop", line=row["cmd"])
