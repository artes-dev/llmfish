"""Count repeated words in synthetic commit subjects without retaining messages."""

from collections import Counter
import re
from corpus import MODEL, eligible, scenarios


def build():
    words = Counter()
    for row in scenarios("train", 64, seed=17659):
        cmd = row["cmd"]
        if not eligible(cmd) or not cmd.startswith("git commit -m "):
            continue
        text = cmd[14:].strip("'" + '"')
        tokens = text.split()
        for i, token in enumerate(tokens):
            if re.fullmatch("[a-z]{3,20}", token):
                slot = "verb" if not i else "final" if i + 1 == len(tokens) else "other"
                words[slot, token] += 1
    with (MODEL / "subjects.tsv").open("w") as out:
        for (kind, word), n in sorted(words.items()):
            if n >= 3:
                print(kind, word, min(n, 255), sep="\t", file=out)


if __name__ == "__main__":
    build()
