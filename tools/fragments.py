"""Learn word-level backoff counts from the same expanded training lines."""

import re
from collections import Counter

from corpus import MODEL
from generator import expanded
from lexicon import BLOCK


def build():
    # Do not learn full examples or unique filename stems. Prefer observations
    # from multiple distinct training commands to synthetic repetitions.
    words = Counter()
    for line in sorted({cmd for cmd, _, _ in expanded()}):
        command, *args = line.split()
        if not re.fullmatch(r"[a-zA-Z0-9._+-]+", command):
            continue
        for arg in set(args):
            if arg in BLOCK or len(arg) < 3 or arg.isdigit():
                continue
            if re.fullmatch(r"[-.a-zA-Z0-9_+]{3,48}", arg):
                words[command, arg] += 1
                words["*", arg] += 1
            if "/" in arg:
                for part in set(arg.split("/")):
                    if re.fullmatch(r"[a-zA-Z][a-zA-Z0-9._-]{2,32}", part):
                        words["/", part] += 1
    with (MODEL / "fragments.tsv").open("w") as out:
        for (command, word), n in sorted(words.items()):
            if n >= (6 if command in ("*", "/") else 2) or (
                word.startswith("--") and command != "*"
            ):
                print(command, word, min(255, n), sep="\t", file=out)


if __name__ == "__main__":
    build()
