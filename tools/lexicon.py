"""Estimate a weighted command-prefix vocabulary and command bigrams."""

import itertools
import os
import math
import re
import tarfile
from collections import Counter, defaultdict

from corpus import MODEL, fetch

# Keep CLI syntax only. Do not learn arbitrary operands, snippets or URLs.
WORD = re.compile(r"[a-zA-Z0-9][a-zA-Z0-9._+-]*")
FLAG = re.compile(r"--?[a-zA-Z][a-zA-Z0-9-]*")
BLOCK = set(
    "delete destroy erase format kill purge prune remove reset shutdown uninstall wipe --delete --force --hard --purge".split()
)


def examples():
    archive = fetch(
        "tldr.tar.gz",
        "https://codeload.github.com/tldr-pages/tldr/tar.gz/499daeff16eb29b22b5c9ac4780af10bc7724ab2",
        "0d0c76b6fb1bd9e632776a0bfa14d70234dce0ca21390d401aad8afa059fd258",
    )
    with tarfile.open(archive) as tar:
        for entry in tar:
            if not re.search(r"/pages/(common|linux)/[^/]+\.md$", entry.name):
                continue
            text = tar.extractfile(entry).read().decode()
            title = text.partition("\n")[0].removeprefix("# ").split()
            if not title or not all(WORD.fullmatch(w) and w not in BLOCK for w in title):
                continue
            for line in re.findall(r"^`([^`]+)`$", text, re.M):
                yield title, line


def manual():
    for title, line in examples():
        words = []
        for token in line.removeprefix("sudo ").split():
            choices = token.removeprefix("{{[").removesuffix("]}}").split("|")
            if len(words) < len(title):
                valid = [title[len(words)]] if title[len(words)] in choices else []
            else:
                valid = [w for w in choices if FLAG.fullmatch(w) and w not in BLOCK]
            if not valid:
                break
            words.append(valid[:2])
            if len(words) == len(title) + 2:
                break
        if len(words) >= len(title):
            for variant in itertools.product(*words):
                yield " ".join(variant)


def head(command):
    words = command.split()
    return " ".join(
        words[: 2 if words and words[0] in ("git", "docker", "sudo", "cargo", "npm", "pip") else 1]
    )


def build(samples):
    counts = Counter()
    for cmd in manual():
        counts[cmd] += 1
    # A subcommand also contributes evidence for its parents. Cap the
    # contribution of large manuals relative to the everyday usage priors.
    for cmd, n in list(counts.items()):
        if " " in cmd:
            counts[cmd.split()[0]] += n
    counts = Counter({cmd: min(n, 30) for cmd, n in counts.items()})
    # Retain recurring argument patterns from successful training sessions.
    # A slot may only bind a directory entry. Never learn literal filenames.
    patterns, packages = Counter(), Counter()
    for row in samples:
        cmd = row["cmd"]
        if row["group"] == "error_fix":
            if (
                row["history"]
                and "command not found" in row["screen"]
                and cmd.startswith("sudo apt install ")
            ):
                packages["apt", row["history"][0].split()[0], cmd.split()[-1]] += 1
            m = re.search(r"No module named '([\w.]+)'", row["screen"])
            if m and cmd.startswith("pip install "):
                packages["pip", m[1], cmd.split()[-1]] += 1
            continue
        files = {name.rstrip("/"): name for name in row["files"] if not name.startswith(".")}
        words = cmd.split()
        if not words or words[0] not in (
            "cd",
            "cat",
            "ls",
            "python",
            "python3",
            "node",
            "bash",
            "sh",
            "cp",
            "mv",
            "less",
            "wc",
            "head",
            "tail",
            "git",
            "tar",
            "chmod",
        ):
            continue
        for i, word in enumerate(words[1:], 1):
            if word.rstrip("/") in files:
                words[i] = "{dir}" if files[word.rstrip("/")].endswith("/") else "{file}"
                if word.endswith("/"):
                    words[i] += "/"
        if any(w.startswith("{") for w in words) and all(
            w in ("{dir}", "{dir}/", "{file}", "add", "+x", "xf", "xzf")
            or FLAG.fullmatch(w)
            or w.isdigit()
            for w in words[1:]
        ):
            patterns[" ".join(words)] += 1
    with (MODEL / "patterns.tsv").open("w") as out:
        for pattern, n in sorted(patterns.items()):
            if n >= 6:
                print(pattern, n, sep="\t", file=out)
    with (MODEL / "packages.tsv").open("w") as out:
        for key, n in sorted(packages.items()):
            if n >= 3 and all(WORD.fullmatch(k) for k in key):
                print(*key, sep="\t", file=out)
    # High-frequency, stable tool syntax missing from the manual pages.
    recurrent = Counter(row["cmd"] for row in samples if row["group"] != "error_fix")
    for cmd, n in recurrent.items():
        if (
            n >= 10
            and re.fullmatch(r"[a-zA-Z0-9_./ +~-]+", cmd)
            and cmd.split()[0]
            in (
                "git",
                "cargo",
                "cmake",
                "make",
                "npm",
                "yarn",
                "pnpm",
                "docker",
                "go",
                "kubectl",
                "python",
                "python3",
                "source",
            )
            and not BLOCK.intersection(cmd.split())
            and not cmd.endswith((".md", ".txt", ".py", ".js", ".yaml"))
            and " install " not in cmd
            and " rm " not in cmd
        ):
            counts[cmd] += n
    priors = []
    for line in (MODEL / "priors.txt").read_text().splitlines():
        if line and not line.startswith("#"):
            weight, cmd = line.split(" ", 1)
            counts[cmd] += int(weight)
            priors.extend([cmd] * (int(weight) // 15 + 1))
    # Marginal counts let the model stop at a word boundary, e.g. before
    # an option or an unseen argument. Combine shared prefixes only once.
    mass = Counter()
    for cmd, weight in counts.items():
        words = cmd.split()
        for i in range(1, len(words) + 1):
            mass[" ".join(words[:i])] += weight
    transitions = defaultdict(Counter)
    for row in samples:
        if row["history"]:
            prev, nxt = head(row["history"][0]), head(row["cmd"])
            if prev in mass and nxt in mass:
                transitions[prev][nxt] += 1
    with (MODEL / "transitions.tsv").open("w") as out:
        for prev, targets in sorted(transitions.items()):
            for nxt, n in sorted(targets.items()):
                if n >= 3:
                    print(prev, nxt, round(100 * n / targets.total()), sep="\t", file=out)
    # Front coding. Adjacent commands share most of their leading bytes.
    previous = ""
    with (MODEL / "syntax.bin").open("wb") as out:
        for cmd, n in sorted(mass.items()):
            shared = len(os.path.commonprefix((previous, cmd)))
            tail = cmd[shared:].encode("ascii")
            out.write(bytes([shared, len(tail), round(8 * math.log2(n + 1))]))
            out.write(tail)
            previous = cmd
    print(f"{len(mass)} syntax prefixes, {len(transitions)} previous commands")
    return list(counts), priors, mass
