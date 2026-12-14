"""Training-only workflows. Emit data records, never execute command text."""

import json
import random

from corpus import MODEL, ROOT, eligible, scenarios
from generator import expanded

CACHE = ROOT / ".cache" / "context"


def projects(seed, count):
    rng = random.Random(seed)
    words = "api backup client cache core config data deploy docs export feature filter graph helper history import input job mail metrics model network notes parser process queue report runner schedule search server setup storage sync test upload user utils web worker".split()
    packages = {"apt": [], "pip": []}
    for row in (MODEL / "packages.tsv").read_text().splitlines():
        source, name, package = row.split("\t")
        packages[source].append((name, package))
    for _ in range(count):
        name = rng.choice(words) + rng.choice(["-", "_", ""]) + rng.choice(words)
        if rng.random() < 0.4:
            name += str(rng.randint(1, 99))
        folder = rng.choice(
            ["docs", "tests", "scripts", "build", "logs", "src", "lib", "tmp", rng.choice(words)]
        )
        suffix = rng.choice(["txt", "md", "log", "json", "csv", "py", "js", "sh", "yaml"])
        file = f"{name}.{suffix}"
        other = rng.choice(words) + rng.choice([".md", ".txt", ".py", ".log"])
        cwd = rng.choice(["~/projects/", "~/work/", "/opt/", "/tmp/"]) + rng.choice(words)
        branch = rng.choice(["feature/", "fix/", "bugfix/", "hotfix/", "release/", "dev/"]) + name
        background = [rng.choice(["pwd", "ls", "ls -la", "git status", "clear", "cd " + cwd])]

        def context(cmd, history=(), files=(), screen="", status=0):
            return dict(
                cmd=cmd,
                cwd=cwd,
                files=list(files),
                history=list(history) + background,
                screen=screen,
                status=status,
            )

        # A new directory, an explicit listing, and later references via relative paths.
        files = [file, other, folder + "/"]
        rng.shuffle(files)
        sub = f"{folder}/{name}"
        yield context(f"cd {sub}", [f"mkdir -p {sub}"], [folder + "/", other])
        yield context(
            rng.choice(["cat ", "less ", "head -n 5 ", "tail -n 10 ", "wc -l "])
            + f"{folder}/{file}",
            ["ls " + folder],
            [folder + "/"],
            f"{other}  {file}",
        )
        yield context(
            f"mkdir {folder}",
            [f"touch {folder}/{file}"],
            [other],
            f"touch: cannot touch '{folder}/{file}': No such file or directory",
            1,
        )
        yield context(
            rng.choice(["cp ", "mv "]) + file + " " + folder + "/", ["mkdir " + folder], files
        )
        yield context(f"cp {file} {file}.bak", ["ls"], files, "  ".join(files))
        yield context(f"tar czf {name}.tar.gz {name}", ["ls"], [name + "/", other])
        yield context(f"tar xzf {name}.tar.gz", ["ls"], [name + ".tar.gz", other])
        yield context(
            rng.choice(["cat ", "less ", "wc -l ", "tail -f "]) + file, ["touch " + file], files
        )
        yield context(
            rng.choice(["cat ", "head -n 5 ", "less "]) + file, ["ls"], [], f"{other}\n{file}"
        )
        yield context(
            f"python3 {name}.py",
            ["ls " + folder, "cd " + folder],
            [other, name + ".py", "pyproject.toml"],
        )
        yield context(
            f"chmod +x {name}.sh",
            ["./" + name + ".sh"],
            [name + ".sh", other],
            "Permission denied",
            126,
        )
        # Command sequences include unrelated recent commands, git state and previously seen operands.
        switch = rng.choice(["git switch -c ", "git checkout -b "]) + branch
        yield context(
            "git add " + file,
            ["git status", switch],
            files,
            f"On branch {branch}\n  modified:   {file}",
        )
        yield context(f"git add {file} {other}", [f"touch {file} {other}", switch], files)
        yield context(
            "git push " + rng.choice(["-u ", "--set-upstream "]) + "origin " + branch,
            ['git commit -m "update ' + name + '"', "git add " + file, switch],
            files,
        )
        yield context("git checkout " + branch, ["git branch " + branch], files)
        yield context("git merge " + branch, ["git checkout main", "git branch " + branch], files)
        yield context("git status", ["git stauts"], files, "git: 'stauts' is not a git command", 1)
        # Successful error recovery and retry sequences.
        tool, package = rng.choice(packages["apt"])
        missing = tool + rng.choice(["", " --version", " " + file])
        yield context(
            f"sudo apt install {package}", [missing], files, f"bash: {tool}: command not found", 127
        )
        yield context(f"sudo apt install {package}", ["sudo apt update", missing], files)
        yield context(missing, [f"sudo apt install {package}", missing], files)
        module, package = rng.choice(packages["pip"])
        run = f"python {name}.py"
        yield context(
            "pip install " + package,
            [run],
            [name + ".py"],
            f"ModuleNotFoundError: No module named '{module}'",
            1,
        )
        yield context(run, ["pip install " + package, run], [name + ".py"])
        yield context(
            "source " + name + "/bin/activate", ["python3 -m venv " + name], [name + "/", other]
        )
        yield context(
            "pip install -r requirements.txt",
            ["source .venv/bin/activate"],
            ["requirements.txt", other],
        )
        # Services, project tooling and bounded output-copy probes.
        yield context(
            "journalctl -u " + name, ["systemctl status " + name], [], name + ".service failed", 3
        )
        yield context(
            rng.choice(["docker logs ", "docker inspect "]) + name,
            ["docker ps"],
            ["Dockerfile"],
            "ID IMAGE NAMES\n12ab local " + name,
        )
        yield context(
            rng.choice(["kubectl logs ", "kubectl describe pod "]) + name,
            ["kubectl get pods"],
            [],
            "NAME STATUS\n" + name + " Running",
        )
        marker, prev, cmd = rng.choice(
            [
                ("Cargo.toml", "cargo build", "cargo test"),
                ("Cargo.toml", "cargo test", "cargo run"),
                ("package.json", "npm install", "npm run dev"),
                ("package.json", "npm run build", "npm test"),
                ("Makefile", "make clean", "make"),
                ("go.mod", "go mod tidy", "go test ./..."),
                ("CMakeLists.txt", "cmake -B build", "cmake --build build"),
                ("docker-compose.yml", "docker compose up -d", "docker compose logs -f"),
            ]
        )
        yield context(cmd, [prev], [marker, other])
        yield context("git status", [cmd, prev], [marker, other])


def rows():
    for cmd, prev, failed in expanded():
        yield dict(cmd=cmd, history=[prev] if prev else [], status=int(failed))
    yield from scenarios("train", 56, seed=99917)
    yield from projects(58265, 22500)


def write():
    CACHE.mkdir(exist_ok=True, parents=True)
    n = examples = 0
    with (CACHE / "gold.jsonl").open("w") as out:
        for row in rows():
            cmd = row.pop("cmd")
            if not eligible(cmd):
                continue
            row.pop("group", None)
            out.write(json.dumps(dict(row, line=cmd), separators=(",", ":")) + "\n")
            n += 1
            examples += len(cmd) - 1
    print(n, "command instances,", examples, "prefixes with stops")


if __name__ == "__main__":
    write()
