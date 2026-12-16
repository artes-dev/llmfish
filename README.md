# llmfish

Local, CPU-only inline command suggestions for Fish.

Run `llmfish` in Fish and type as usual. Typing `git sta` shows `tus` in gray after the cursor. Press **Right** or **Ctrl+F** to insert the suggestion, keep typing to ignore it, or press **Enter** to run only what is already in the prompt. Type `exit` to return to the parent Fish shell.

Most keystrokes are answered in ~1.4 ms by a 3 MB embedded predictor that uses command syntax along with your Fish history, directory listing, project manifests, and Git state. When it has no confident suggestion, llmfish selectively falls back to a local 105 MB [terllm v5](https://huggingface.co/partum/terllm/tree/d80936a6cea7539fe6915b6e8ff30b8a07c0756c/v5) model via llama.cpp, and finally to a full-history prefix search. Once built, inference needs no server, GPU, Python, or network connection.

## Install on Linux

Tested on x86-64 Linux with Fish 4.9.3. The default build requires Fish, Bash, a recent stable Rust toolchain with Cargo, a linker, CMake, a C++ compiler, Clang with `libclang`, `curl`, and GNU coreutils.

```sh
git clone https://github.com/artes-dev/llmfish.git
cd llmfish
./setup.sh --install
```

The first run downloads the pinned 105 MB [terllm v5 Q4_K_M](https://huggingface.co/partum/terllm/tree/d80936a6cea7539fe6915b6e8ff30b8a07c0756c/v5) weights to `.cache/terllm-v5.gguf` (verified by SHA-256 and reused on later runs), builds the release binary, and symlinks `functions/llmfish.fish` into your Fish functions directory. It leaves `config.fish` untouched and refuses to overwrite an unrelated function. Keep the checkout at its installed path.

### Compact-only install

To skip llama.cpp and the 105 MB GGUF download:

```sh
./setup.sh --compact --install
```

This build only needs Fish, Bash, Rust with Cargo, and a linker. On a standard build, you can also run a single compact-only session with `LLMFISH_FALLBACK=0 llmfish`.

### Trying, upgrading, and uninstalling

- Try without installing the Fish function: run `./setup.sh` and launch `./target/release/llmfish`.
- Check the installed build: `llmfish --version`.
- Upgrade: pull the latest changes, run `./setup.sh --install`, and open a new terminal. The earlier `./setup.sh --terllm` flag still works as an alias for the default build.
- Uninstall: run `./setup.sh --uninstall` from the checkout and restart Fish. This removes only this checkout's symlink and leaves `target/` and `.cache/` in place.

## Usage

Run `llmfish` inside any directory. In a project with `package.json`, `Cargo.toml`, or a `Makefile`, typing `npm run ...` or `cargo ...` draws from local scripts, features, and dependencies. Inside a Git repository, commands like `git switch ...` pick up recent local branches and modified tracked files.

### Auto-start in Fish

By default, `./setup.sh --install` only makes the `llmfish` command available. To start it automatically in new interactive terminals, create a `conf.d` file (adjust `bin` if you cloned somewhere other than `~/llmfish`):

```fish
mkdir -p "$__fish_config_dir/conf.d"
echo 'set -l bin "$HOME/llmfish/target/release/llmfish"
if status is-interactive; and isatty stdin; and isatty stdout
    if not set -q LLMFISH_ACTIVE; and not set -q fish_private_mode; and test -x "$bin"
        set -gx LLMFISH_FISH (status fish-path)
        exec "$bin"
    end
end' >? "$__fish_config_dir/conf.d/llmfish-autorun.fish"
```

Open a new terminal and run `echo $LLMFISH_ACTIVE`; it should print `1`. The startup snippet skips private sessions, non-interactive shells, shells already inside llmfish, and missing binaries. Because it uses `exec`, a single `exit` closes the terminal.

To force compact-only mode with autorun, add `set -gx LLMFISH_FALLBACK 0` right before `exec "$bin"`.

To disable autorun, rename the file and open a new terminal (do this before uninstalling, since `./setup.sh --uninstall` does not touch `conf.d`):

```fish
mv -i "$__fish_config_dir/conf.d/llmfish-autorun.fish"{,.disabled}
```

### Model modes

From a normal Fish shell, you can pick the backend at launch:

```fish
llmfish                                                     # smart fallback (default)
LLMFISH_FALLBACK=0 llmfish                                  # compact predictor only
LLMFISH_MODEL="$HOME/llmfish/.cache/terllm-v5.gguf" llmfish # terllm v5 only
LLMFISH_FALLBACK=/path/to/model.gguf llmfish                # custom fallback weights
```

In the default smart-fallback mode, the compact predictor runs first. On a miss, llmfish waits 0.4 ms for another edit so rapid input can cancel stale work, checks whether the line already looks finished, and only then queries `terllm v5`. It compares v5's proposed text against the compact model's next-character probabilities and local context, keeping likely word completions while stopping before guessed arguments.

The default build locates `.cache/terllm-v5.gguf` relative to the release binary, so you can launch it from any directory. If the file is missing or fails to load, llmfish falls back to compact-only predictions (run `./setup.sh` to restore the verified weights; older `.cache/terllm.gguf` files are ignored). Explicit GGUF paths require the standard build, and setting both `LLMFISH_MODEL` and `LLMFISH_FALLBACK` is an error.

## Configuration

| Variable | Default | What it controls |
| --- | --- | --- |
| `LLMFISH_FALLBACK` | Smart v5 | Set to `0` for compact-only mode, or to a `.gguf` path to override the fallback weights. |
| `LLMFISH_MODEL` | Unset | Path to a `.gguf` model to run standalone. Leave `LLMFISH_FALLBACK` unset when using this. |
| `LLMFISH_FALLBACK_DELAY_US` | `400` | Microseconds to wait for another edit before starting v5 on a miss (`0` to `10000`). |
| `LLMFISH_HISTORY` | `all` | `all` enables full-history fallback on misses. A number (`0` to `10000`) caps history and disables full search; `20` uses recent history only; `0` disables history and personalization. |
| `LLMFISH_SCREEN_LINES` | `6` | Visible terminal rows above the prompt to inspect (`0` to `6`). Screen text can still include earlier commands when history is off. |
| `LLMFISH_PROJECT` | `1` | Set to `0` to skip reading project manifests. |
| `LLMFISH_GIT` | `1` | Set to `0` to skip local Git queries. |
| `LLMFISH_PATHS` | `1` | Set to `0` to skip lazy subdirectory lookups (the current directory listing is still used). |
| `LLMFISH_PERSONALIZE` | `0` | Set to `1` to learn successful commands on disk (see [Local personalization](#local-personalization)). |

Standalone GGUF sessions (`LLMFISH_MODEL`) use at most 20 recent commands and skip project manifests, Git, nested path lookups, and personalization. Full-history fallback still applies after a miss.

To try bare model predictions without optional context, launch from Fish with:

```fish
LLMFISH_HISTORY=0 LLMFISH_SCREEN_LINES=0 LLMFISH_PROJECT=0 LLMFISH_GIT=0 LLMFISH_PATHS=0 llmfish
```

Inside a session, `echo $fish_autosuggestion_enabled` prints `0` because Fish's built-in autosuggestions are turned off while llmfish is active.

## Context and privacy

After setup, inference runs strictly in the local process with no network calls. By default, llmfish saves no commands to disk; it only creates a private temporary directory (`0700`) with two named pipes that is removed on normal exit. Fish's own history settings still apply, and llmfish refuses to start in private mode (`fish --private`).

Common credential markers and model delimiters are filtered out, but this is best-effort. Secrets visible on screen, in history, or in project files can still reach the local process, so exit llmfish before sensitive work.

| Source | What llmfish reads |
| --- | --- |
| Command buffer | Single-line buffer when the cursor is at the end of the line (2 to 240 bytes). Skips leading-space input, search mode, the completion pager, and input during commands like `read -s`. |
| Fish history | Up to 1,000 entries by default (the newest 20, capped at 160 bytes each, supply recent context). Older entries are searched only via [full-history fallback](#full-history-fallback). |
| Visible screen | Up to 6 visible rows above the prompt (240 bytes total) from the current session for filenames, service names, containers, and pods. The relay still tracks screen cells for rendering when `LLMFISH_SCREEN_LINES=0`. |
| Files and paths | Working directory, last exit status, and up to 128 non-hidden entries in the current directory. For relative paths like `cat src/ui/co`, a background worker lists that subdirectory on demand (up to 6 levels, 256 entries per directory, 8 directories per prompt, skipping hidden paths and symlinks). |
| Project manifests | Regular files up to 256 KiB in the current directory (`package.json`, `Cargo.toml`, `pyproject.toml`, `requirements.txt`, `Makefile`, `go.mod`) to extract scripts, features, targets, and dependency names. Scripts are never executed. |
| Git state | Runs `/usr/bin/git` locally (80 ms timeout, 512 KiB output cap) for the current branch, up to 48 recent local branches, and best-effort dirty hints for up to 512 tracked paths by comparing index metadata against file sizes and timestamps. |

### Full-history fallback

When `LLMFISH_HISTORY` is unset or `all`, llmfish can suggest the most recent eligible command from your saved Fish history that starts with your exact, case-sensitive input. It only runs when the enabled models and context sources have no suggestion, and it never replaces a model prediction with an older command.

On the first miss that needs older entries, a separate worker reads the active saved history via `fish --no-config`, builds an in-memory prefix index, and updates it with commands from the current session. Typing and model predictions continue while it loads, though that first history lookup takes longer and memory grows with the number of eligible commands. Deleting or clearing history resets the index, `history merge` picks up commands from other Fish sessions, and the index is discarded on exit.

The search has no entry-count limit, but it restricts matches to plain ASCII single-line commands up to 120 bytes and filters out shell operators and common credential markers. To keep the default 1,000-entry window without full-history search, run `LLMFISH_HISTORY=1000 llmfish`.

### Local personalization

Personalization is off by default. To opt in for a compact or smart-fallback session:

```fish
LLMFISH_PERSONALIZE=1 llmfish
```

After two successful runs of the same command in one working directory during opted-in sessions, llmfish can favor it, including its flags and arguments. Matches are ranked by frequency, recency, and the two preceding commands; the shared models stay unchanged.

Opting in stores up to 512 observations across directories in `$XDG_STATE_HOME/llmfish/preferences` (default `~/.local/state/llmfish/preferences`), written with mode `0600` inside a `0700` directory. The directory and up to two preceding commands are hashed, while the completed command and arguments are stored in plain text. Failed commands, leading spaces, commands outside Fish history, shell operators, and common credential markers are excluded, though filters can still miss secrets.

Use `LLMFISH_HISTORY=0` to disable both reading and learning preferences. Starting without `LLMFISH_PERSONALIZE=1` leaves the file unused. To erase saved preferences without touching Fish history, exit opted-in sessions and run `llmfish --forget`.

## How it works

`llmfish` spawns a child Fish process in a pseudo-terminal and loads an embedded `integration.fish`. Editing bindings report the live command buffer over named pipes to a Rust relay, which tracks the terminal with `vt100` to draw ghost text only over empty cells on the current row. Before inserting a suggestion, the relay re-verifies the prefix; typing a character that matches the displayed text reuses the visible remainder without re-running inference. Only printable ASCII suffixes that fit the row are shown, and suggestions containing control characters, command separators, redirections, or substitutions are rejected.

A background collector thread gathers directory listings, older history, project manifests, Git state, and optional preferences so disk I/O and subprocesses never block keystrokes. Late snapshots can refine the current suggestion and are dropped as soon as you edit or change prompts. The first prompt includes the initial history transfer.

The embedded compact predictor combines a syntax index with a contextual character model trained using `terllm v5`. Its decoder keeps up to three continuations at each step, copies whole operands or relative paths from context, and can complete several words in one pass (for instance, after `mkdir shelf` and `pwd` in a directory with `calculator.md`, `cp cal` can suggest `culator.md shelf/`). A learned scorer weighs full completion, keystrokes saved, and the cost of extending an already finished command, either trimming the result or staying silent.

When smart fallback calls `terllm v5`, it runs a quantized SmolLM2-135M fine-tune with a cached prompt prefix (up to 6 history entries / 280 bytes, 2 history matches, a short directory listing, and 8 matching names) and generates up to 24 tokens. Standalone v5 prepares that context on every prompt; smart fallback defers it until a compact miss.

### Fish integration and caveats

- Inside a session, Fish's built-in autosuggestions are disabled while Tab completion stays with Fish. For Fish 4.9's bundled `npm run` completion, llmfish skips the script lookup when neither the current directory nor any parent contains `package.json` (user and vendor completions still take precedence).
- Default Fish key bindings are the primary tested setup; custom bindings can shadow suggestion triggers.
- Wrapped lines, right prompts, some prompt themes, and unusual terminal escape sequences can suppress or disturb the overlay.
- Because `llmfish` runs a child Fish process, shell state changes like `cd` stay scoped to that session.
- The compact model handles familiar CLI syntax and local names well, but has limited ability to invent novel operands or finish free-form text. See [model/README.md](model/README.md) for architecture notes, training details, and limitations.

## Performance

Measured on x86-64 Linux with Fish 4.9.3 (interactive timings exclude monitor refresh; warm RSS covers the `llmfish` process excluding Fish):

| Mode | Common prefix (median / p95) | v5-only prefix (median / p95) | Warm RSS | Weights |
| --- | ---: | ---: | ---: | ---: |
| Smart fallback (default) | 1.40 / 2.06 ms | 12.37 / 15.51 ms | ~172 MiB | 108.6 MB |
| Compact only | 1.35 / 2.10 ms | - | ~19 MiB | 3.1 MB |
| terllm v5 only | 12.94 / 15.19 ms | 14.59 / 16.95 ms | ~160 MiB | 105.5 MB |

- With 10,000 synthetic history entries plus project scripts, Git branches, and nested paths, compact suggestions took 1.38 ms median / 2.02 ms p95 across 100 warm trials. Indexing the default 1,000-entry window added ~4 ms to the first prompt compared with 20 entries.
- On a 50,000-command [full-history fixture](model/README.md#full-history-fallback-timing), the first fallback lookup took 114 ms median with smart fallback (~6.5 MiB extra RSS for the background index). Warm lookups took 6.11 ms median with smart fallback (including the v5 check) and 1.28 ms compact-only.

On a [paired replay](model/README.md#compact-with-terllm-v5-fallback) of 5,480 incomplete commands:

| Mode | Coverage | Precision | Exact full match |
| --- | ---: | ---: | ---: |
| Compact only | 69.1% | 85.3% | 40.1% |
| terllm v5 only | 81.5% | 66.6% | 44.1% |
| Smart fallback | 85.0% | 79.2% | 44.1% |

On compact misses, smart fallback reached 52.9% precision versus 38.4% when calling v5 on every miss. Across 1,200 synthetic probes targeting the six context sources, exact matches rose from 60 to 840 (with 68.9% coverage and 40.3% exact matches on the broader 4,110-command compact replay). Offline replays don't measure real user acceptance; see [evaluation and limitations](model/README.md#additional-context-evaluation) and [per-source results](model/source-benchmark.txt) for full numbers and test conditions.

## Testing

```sh
cargo test --locked --release
cargo clippy --locked --release --all-targets -- -D warnings
./tests/install.sh
python3 tests/interactive.py
python3 tests/context_pty.py
python3 tests/history_pty.py
```

The Python suites run the compiled release binary against real Fish sessions using temporary homes. They require Python 3, `pexpect`, Fish 4.9 terminal query behavior, and `/usr/bin/git`:

- `tests/interactive.py` checks accepting and ignoring suggestions, editing, history, screen context with history off, silent input, resizing, and warm latency probes. Run with `TEST_TERLLM=default` to verify default v5 loading, the compact-only override, and full-history lookup after a skipped decode, or `TEST_TERLLM=1` to test standalone v5.
- `tests/context_pty.py` tests the six context sources (temporary Git repo, 10,000-entry history, changing manifests, locked preferences file) and first-prompt latency.
- `tests/history_pty.py` tests 50,000 synthetic history entries, blocked reads, cancellation, history mutations, numeric limits, and warm latency with and without full-history fallback.

See [model/README.md](model/README.md) to regenerate weights or run paired replay comparisons.

## Credits

- Command syntax and examples from the [tldr-pages team and contributors](https://github.com/tldr-pages/tldr) ([CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)).
- Training sessions and [terllm v5](https://huggingface.co/partum/terllm/tree/d80936a6cea7539fe6915b6e8ff30b8a07c0756c/v5) weights from [terllm](https://github.com/partum55/terllm) by partum ([MIT](model/TERLLM-LICENSE)).
- Local GGUF inference via [llama.cpp](https://github.com/ggml-org/llama.cpp) and [llama-cpp-2](https://github.com/utilityai/llama-cpp-rs).
- Terminal parsing via [vt100](https://github.com/doy/vt100-rust).

See [model/README.md](model/README.md) for source versions and dataset transformations.
