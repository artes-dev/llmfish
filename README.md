# llmfish

An opt-in Fish plugin for local, inline command suggestions. Run `llmfish` in
Fish, type `git sta`, and look for a gray `tus`. Press **Right** or **Ctrl+F**
to insert the displayed text. **Enter** runs only what's in the editor.
Keep typing to ignore the suggestion. Type `exit` to return to the parent Fish.

## Install on Linux

The default build embeds a 3.09 MB command predictor. It needs Fish, a recent
stable Rust toolchain with Cargo, a linker and Bash for setup. Tested on
x86-64 Linux with Fish 4.9.3. The first build fetches Rust dependencies.
Inference needs no server, GPU, Python or separate model download.

```sh
git clone https://github.com/artes-dev/llmfish.git
cd llmfish
./setup.sh --install
```

Setup compiles the release binary and symlinks one autoload function into
the Fish configuration directory. It leaves `config.fish` alone and refuses to
replace an unrelated function. Keep this checkout at its installed path.
Run setup again after changing the code or embedded model.

To try without installing the function, run `./setup.sh` and then
`./target/release/llmfish`. Run `llmfish --version` to check the installed
build. To uninstall, run `./setup.sh --uninstall` from this checkout and
restart Fish. This removes only this checkout’s symlink. Compiled files
stay under `target/` and any optional downloads stay in `.cache/`.

## Try it in a project

Run `llmfish` in a project directory. If `package.json` defines a script
called `verify:quartz`, typing `npm run veri` can suggest `fy:quartz`.
In a Git repository, try `git switch fea` if a branch starts with `fea`.
Press **Right** to accept a suggestion and review the command before
pressing **Enter**.

To try the predictor without optional context, exit that session and run
the following from ordinary Fish.

```fish
LLMFISH_HISTORY=0 LLMFISH_SCREEN_LINES=0 LLMFISH_PROJECT=0 LLMFISH_GIT=0 LLMFISH_PATHS=0 llmfish
```

Inside that session, `echo $fish_autosuggestion_enabled` should print `0`.
Type `cargo bu` and pause. A gray `ild` is a model prediction. The exact
suggestion can vary with directory contents. Use `exit` before starting
another session.

## Context and privacy

After setup, inference runs entirely in the local process. The plugin sends
no prompts over the network. By default it saves no commands. It uses a
private directory containing two named pipes, removed on normal exit.
Fish's own history settings still apply.

* Fish reports the single-line buffer at the end of a line, starting at two
  characters and capped at 240 bytes. The plugin skips leading-space input,
  search, the pager, and input during commands such as `read -s`. The launcher
  refuses private Fish sessions.
* The compact predictor indexes up to **1,000 Fish history entries** in
  memory by default. The newest 20 entries still supply recent context,
  limited to 160 bytes each. Fish sends older entries once through the
  private pipe at startup and again after switching or clearing history.
  The index keeps eligible plain commands up to 120 bytes and looks up at
  most 20 older matches for a specific prefix. It is discarded on exit.
* Up to six recent visible terminal rows (240 bytes total) can supply
  diagnostic filenames, service names, container names and pod names.
  These rows can include earlier commands, prompts and output. Only the
  current session's visible screen is used. The relay tracks cells in
  memory for display even with screen suggestions off.
* The working directory, exit status and non-hidden names from up to 128
  directory entries are available at each prompt. For a relative path
  such as `cat src/ui/co`, a background worker can list that subdirectory
  on demand. It checks up to six levels and 256 entries per directory,
  at most eight directories per prompt, skipping hidden paths and symlinks.
* **Project context reads file contents.** The collector checks
  `package.json`, `Cargo.toml`, `pyproject.toml`, `requirements.txt`,
  `Makefile` and `go.mod` in the current directory. It only reads regular
  files up to 256 KiB each. It extracts names such as scripts, features,
  targets and dependencies. It never runs the scripts.
* In Git repositories, the collector can invoke `/usr/bin/git` locally
  to identify the current branch, up to 48 recent local branches and
  potentially modified tracked files. It compares index metadata with
  file sizes and timestamps for up to 512 paths. These hints can miss
  changes or show files whose contents are unchanged. Each Git query
  has an 80 ms budget and a 512 KiB output cap.
* Common credential markers and model delimiters are filtered. This is
  best effort. Secrets visible on screen, in history or in project data
  may still reach the local process. Exit before sensitive work.

### Launch settings

| Setting | Default | What it controls |
| --- | ---: | --- |
| `LLMFISH_HISTORY` | `1000` | Fish commands to consider, up to 10,000. Use `20` for recent history alone or `0` to disable history and personalization. |
| `LLMFISH_SCREEN_LINES` | `6` | Visible terminal rows to use, from 0 to 6. Screen text can include previous commands even when history is off. |
| `LLMFISH_PROJECT` | `1` | Set to `0` to skip reading project files. |
| `LLMFISH_GIT` | `1` | Set to `0` to skip Git queries. |
| `LLMFISH_PATHS` | `1` | Set to `0` to skip nested lookups. The current directory listing remains available. |
| `LLMFISH_PERSONALIZE` | `0` | Set to `1` to [learn successful commands on disk](#local-personalization). |

These defaults apply to compact and fallback sessions. GGUF-only sessions
use at most 20 recent commands and skip project, Git, personalization and
nested lookups.

## Local personalization

Personalization is off by default. To opt in for a compact or fallback
session, start it from Fish with the following setting.

```fish
LLMFISH_PERSONALIZE=1 llmfish
```

After two successful uses of the same command in one working directory,
the predictor can favor it, including its flags and arguments. Frequency,
recency and the preceding two commands determine which match wins. Only commands
observed during opted-in sessions count. The shared model stays unchanged.

**Opting in stores command text on disk.** The worker keeps up to 512
observations across directories in `$XDG_STATE_HOME/llmfish/preferences`
(default `~/.local/state/llmfish/preferences`). The file has mode 0600 in a
0700 directory. The directory and up to two preceding commands are
represented by hashes. The completed command and arguments are plain text. The worker
excludes failed commands, leading spaces, commands outside Fish history,
shell operators and common credential markers. Filters can miss secrets.
Use `LLMFISH_HISTORY=0` to disable both reading and learning preferences.

Exit opted-in sessions and run `llmfish --forget` in the parent shell to
erase the preference file. This leaves Fish history unchanged. Starting
without `LLMFISH_PERSONALIZE=1` leaves the saved file unused.

## How it works

The Fish function starts a child Fish in a pseudo-terminal. The child loads
`integration.fish`, embedded at build time. Its editing bindings report the
actual command buffer to a Rust relay. The relay uses a VT screen model to
draw the suggestion outside the editable buffer and checks the prefix again
on acceptance. Only printable ASCII suffixes that fit the row are shown.
Suggestions containing control characters, command separators, redirections
or substitutions are rejected. Review the resulting command before running it.

A background worker prepares snapshots of the directory, older history,
project metadata, Git state and optional preferences. The predictor
uses the context already in memory and can refine a suggestion when new
information arrives. A change of prompt or edit invalidates late results.
The first Fish prompt includes the initial history transfer.

The predictor combines known command syntax with a contextual character model
trained using terllm v5. The model looks at recent commands, the current
directory, filenames, visible words and the last exit status. It can
suggest several words in one pass. For example, after `mkdir shelf` and
`pwd`, with `calculator.md` and `shelf/` in the directory, typing `cp cal`
can suggest `culator.md shelf/`.

The decoder keeps up to three continuations at each step. It can copy a
whole argument from context, including a relative path assembled from
a recent directory listing. A learned scorer weighs full completion,
typing saved and the cost of extending a finished command. It may return
a shorter suggestion or stay quiet. The worker cancels stale searches and
reuses the visible remainder when you type a matching character.

This model specializes in the inline Fish interface. It can generate new
combinations of familiar syntax and names, but has limited ability to invent
novel operands, infer unseen command sequences or finish free-form text.
It can guess wrong, stop partway or offer nothing. See the
[model notes and paired benchmarks](model/README.md) for the tradeoff
between precision and coverage.

Inside this session, the plugin disables native autosuggestions and preserves
Tab completion. User bindings take precedence and can prevent particular keys
from triggering suggestions. The default Fish bindings are the primary tested
configuration. Wrapped input, some prompt themes, or unusual terminal escape
sequences can suppress or disturb the overlay. Each session has its own
working directory and shell state, so changes such as `cd` stay in that session.

## Performance

In a local Fish test with 10,000 synthetic history entries, suggestions
using older history, project scripts, Git branches or nested paths took
**1.38 ms median and 2.02 ms p95** across 100 warm trials. Indexing the
default 1,000 entries added about 4 ms to the first prompt compared with
the 20-entry setting.

The six sources improved full matches from 60 to 840 on 1,200 synthetic
cases designed to exercise them. On the broader 4,110-command replay,
the compact model still offered suggestions on 68.9% of prefixes and
completed 40.3% of commands exactly. These tests do not measure real
user acceptance. See the [evaluation and limitations](model/README.md#additional-context-evaluation)
and [per-source results](model/source-benchmark.txt).

## Optional terllm backend

To run the v5 neural model, install CMake, a C++ compiler, Clang with
libclang, curl and GNU coreutils. From this checkout run the following in Fish.

```fish
./setup.sh --terllm
LLMFISH_MODEL="$PWD/.cache/terllm-v5.gguf" ./target/release/llmfish
```

This verifies the pinned 105 MB [terllm v5 Q4_K_M](https://huggingface.co/partum/terllm/tree/d80936a6cea7539fe6915b6e8ff30b8a07c0756c/v5)
download against its SHA-256 and enables llama.cpp. Setup leaves any older
`.cache/terllm.gguf` in place. Update any explicitly configured model paths
to select v5. For the installed function use `./setup.sh --terllm --install`
and set the same variable when launching `llmfish`. Without the variable,
either build uses the compact model. Rebuilding with plain `./setup.sh`
removes GGUF support from the binary.

For higher coverage with the same optional build, set `LLMFISH_FALLBACK`
instead of `LLMFISH_MODEL`. Both models stay resident. The compact model
answers first, and llama.cpp runs only if the compact model abstains.

```fish
LLMFISH_FALLBACK="$PWD/.cache/terllm-v5.gguf" ./target/release/llmfish
```

This mode keeps the full GGUF size and can take longer on fallback requests
because they include context preparation.

The optional backend keeps a quantized SmolLM2-135M fine-tune resident,
precomputes context, reuses a shared token prefix and generates up to 24
tokens. Its prompt includes up to six history entries (280 bytes), two
history matches, a short directory listing and eight matching names.

## Verify

```sh
cargo test --locked --release
cargo clippy --locked --release --all-targets -- -D warnings
./tests/install.sh
python3 tests/interactive.py
python3 tests/context_pty.py
```

Both Python tests require Python 3 and pexpect, Fish 4.9 terminal query
behavior, and a completed release build. They run the actual model and Fish
with temporary homes. The first checks accepting and ignoring suggestions, edits,
history, screen context with history disabled, silent input and resizing.
Its timing probe measures warm prefix-to-PTY output and matching next keys
for `git st` and `cargo bu`. It separately times generated continuations
for `head -n 5 n` and `cat /e`. The second tests the six context sources
using a temporary Git repository, synthetic 10,000-entry history, changing
manifests and a locked preferences file. It also measures time to the first
prompt separately and requires Git at `/usr/bin/git`. Timings exclude
monitor refresh.

To check the optional backend, run `./setup.sh --terllm` and
`TEST_TERLLM=1 python3 tests/interactive.py`. See the
[model notes](model/README.md) to regenerate the weights or replay the
same prefixes on both engines.

## Credits

The embedded model uses examples from the [tldr-pages team and contributors](https://github.com/tldr-pages/tldr)
([CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)) and sessions
from [terllm](https://github.com/partum55/terllm) ([MIT](model/TERLLM-LICENSE)).
The [model notes](model/README.md) describe the transformations and source versions.
The optional [terllm v5](https://huggingface.co/partum/terllm/tree/d80936a6cea7539fe6915b6e8ff30b8a07c0756c/v5) weights by
partum run via [llama.cpp](https://github.com/ggml-org/llama.cpp) and
[llama-cpp-2](https://github.com/utilityai/llama-cpp-rs). Terminal parsing
uses [vt100](https://github.com/doy/vt100-rust).
