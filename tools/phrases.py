"""Position-sensitive vocabulary from the public manual and training sessions."""

from collections import Counter
import re

from corpus import MODEL, scenarios, eligible
from generator import expanded
from lexicon import BLOCK, head, examples


def routes():
    # Only reviewed CLI vocabulary can create new words. Weight these
    # continuations by history rather than storing whole sessions.
    allowed = set("""git status branch remote log diff stash list show ls-files
        --show-current --oneline --short --stat --cached --staged --all
        -a -s -v -l -r -h -u -b -la -al -n -5 -10 --version --help
        ls du df pwd which whoami uname ps docker compose images version config
        kubectl get pods services namespaces deployments top nodes
        cargo check test build run fmt --release npm start run dev build test
        yarn pnpm make go test ./... python python3 pip pip3 list freeze
        --graph --decorate --verbose systemctl journalctl --user""".split())
    result = Counter()
    for row in scenarios("train", 18, seed=98173):
        cmd = row["cmd"]
        history = row["history"]
        if not eligible(cmd) or " " not in cmd or not all(w in allowed for w in cmd.split()):
            continue
        result["*", cmd] += 1
        if history and not row["status"]:
            prev = head(history[0])
            if re.fullmatch("[a-zA-Z0-9_+ .-]+", prev):
                result[prev, cmd] += 1
    with (MODEL / "routes.tsv").open("w") as out:
        for (key, command), n in sorted(result.items()):
            if n >= 3:
                print(key, command, min(255, n), sep="\t", file=out)


def build():
    # Remember syntax and repeated parts of words. Avoid one-off names and
    # actual argument lists. Local names are bound at prediction time.
    words = Counter()
    texts = set(cmd for cmd, previous, _ in expanded() if not previous)
    texts.update(row["cmd"] for row in scenarios("train", 10, seed=230019) if eligible(row["cmd"]))
    for cmd in sorted(texts):
        program, *tail = cmd.split()
        if not re.fullmatch(r"[a-zA-Z0-9_+.-]+", program) or program in BLOCK:
            continue
        previous = program
        for arg in tail:
            if (
                re.fullmatch(r"[-a-zA-Z0-9_+.]{2,44}", arg)
                and arg not in BLOCK
                and not arg.startswith(".")
            ):
                words[program, arg] += 1
                if previous != program and re.fullmatch(r"[-a-zA-Z0-9_+.]{1,32}", previous):
                    words[program + " " + previous, arg] += 1
                words["*", arg] += 1
            for bit in set(re.findall(r"[a-zA-Z]{3,32}", arg)):
                if bit not in BLOCK:
                    words["/", bit] += 1
            previous = arg
    for title, example in examples():
        # Include placeholder components such as "directory" or "filename"
        # even if expansion substituted many distinct example operands.
        for token in set(re.findall(r"[a-zA-Z]{3,32}", example)):
            if token not in BLOCK:
                words["/", token] += 1
    with (MODEL / "lexemes.tsv").open("w") as out:
        for (key, word), n in sorted(words.items()):
            if n >= (4 if key in ("*", "/") else 2) or (
                word.startswith("--") and key not in ("*", "/")
            ):
                print(key, word, min(255, n), sep="\t", file=out)


if __name__ == "__main__":
    build()
    routes()
