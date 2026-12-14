"""Count recurring word, flag and path components in the training manuals."""

import re
from collections import Counter, defaultdict
import tarfile

from corpus import MODEL, CACHE
from lexicon import BLOCK, examples


def build():
    parts = Counter()
    # Validate the same pinned archive and give command examples more weight
    # than prose. Keep paths as separate components, including extensions.
    for _, example in examples():
        for word in re.findall(r"[a-zA-Z]{3,28}", example):
            parts[word] += 6
        for flag in re.findall(r"--[a-z][a-z-]{2,32}", example):
            parts[flag] += 8
        for pair in re.findall(r"[a-zA-Z0-9_-]{2,20}/[a-zA-Z0-9_-]{2,20}", example):
            parts[pair] += 4
        for pair in re.findall(r"[a-zA-Z0-9_-]{2,20}\.[a-zA-Z0-9]{1,8}", example):
            parts[pair] += 4
    with tarfile.open(CACHE / "tldr.tar.gz") as tar:
        for entry in tar:
            if not re.search(r"/pages/(common|linux)/[^/]+\.md$", entry.name):
                continue
            for line in tar.extractfile(entry).read().decode().splitlines():
                if line.startswith(("- ", "> ")) and "https:" not in line:
                    for word in re.findall(r"\b[a-z]{3,24}\b", line):
                        parts[word] += 1
    # Store shared continuations only when the user's partial token favors
    # one spelling. Complete words contribute stop observations.
    prefixes = defaultdict(Counter)
    for word, count in sorted(parts.items()):
        if count < 3 or word in BLOCK:
            continue
        start = 4 if word.startswith("--") else 2
        for n in range(start, len(word) + 1):
            prefixes[word[:n]][word[n:]] += count
    with (MODEL / "subwords.tsv").open("w") as out:
        for stem, v in sorted(prefixes.items()):
            total = sum(v.values())
            if total < 8 or v[""] * 5 >= total:
                continue
            winner, mass = v.most_common(1)[0]
            if not winner:
                continue
            # Emit only the portion that still has substantial support.
            if mass / total < 0.48:
                for i in range(1, len(winner) + 1):
                    p = sum(n for tail, n in v.items() if tail.startswith(winner[:i]))
                    if p / total < 0.64:
                        break
                    mass = p
                else:
                    i = len(winner) + 1
                winner = winner[: i - 1]
            if winner:
                print(stem, winner, round(mass / total * 255), sep="\t", file=out)


if __name__ == "__main__":
    build()
