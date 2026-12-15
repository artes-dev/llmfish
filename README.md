# llmfish

An opt-in Fish plugin for local, inline command suggestions. Run `llmfish` in
Fish, type `git sta`, and look for a gray `tus`. Press **Right** or **Ctrl+F**
to insert the displayed text. **Enter** runs only what's in the editor.
Keep typing to ignore the suggestion. If you start `llmfish` manually,
type `exit` to return to the parent Fish.

## Install on Linux

**Smart fallback is on by default.** The embedded 3.09 MB predictor
answers first. On a miss, llmfish decides whether to ask the local
terllm v5 model. Both models run on your CPU. Inference needs no server,
GPU, Python or network connection.

Install Fish, Bash, a recent stable Rust toolchain with Cargo, a linker,
CMake, a C++ compiler, Clang with libclang, curl and GNU coreutils.
Tested on x86-64 Linux with Fish 4.9.3.

```sh
git clone https://github.com/artes-dev/llmfish.git
cd llmfish
./setup.sh --install
```

The first build fetches Rust dependencies and downloads the pinned
105 MB [terllm v5 Q4_K_M](https://huggingface.co/partum/terllm/tree/d80936a6cea7539fe6915b6e8ff30b8a07c0756c/v5)
weights. Setup checks the SHA-256 digest and reuses a valid file
at `.cache/terllm-v5.gguf`. It compiles the release binary and symlinks
one autoload function into the Fish configuration directory. It leaves
`config.fish` alone and refuses to replace an unrelated function.

**Upgrading an existing install?** Run `./setup.sh --install` from the
updated checkout and open a new terminal. The standard autorun snippet
below picks up smart fallback automatically. Keep the checkout at its
installed path.

**For a compact-only install**, run `./setup.sh --compact --install`.
This skips llama.cpp and the GGUF download. It requires only Fish,
Bash, Rust with Cargo and a linker. For a single compact-only session
with the standard build, run `LLMFISH_FALLBACK=0 llmfish` from Fish.

To try without installing the function, run `./setup.sh` and then
`./target/release/llmfish`. Run `llmfish --version` to check the installed
build. To uninstall, run `./setup.sh --uninstall` from this checkout and
restart Fish. This removes only this checkout’s symlink. Compiled files
stay under `target/` and the downloaded weights stay in `.cache/`.

## Start automatically in Fish

By default, `./setup.sh --install` makes the `llmfish` command available.
To start it automatically in new interactive terminals, paste this block
into Fish after setup. If you cloned the repository somewhere other than
`~/llmfish`, adjust the `bin` path first.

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

Open a new terminal and run `echo $LLMFISH_ACTIVE`. It should print `1`.
The startup file skips private sessions, noninteractive scripts and shells
already running inside llmfish. If the binary is missing, Fish starts
normally. With autorun, `exec` replaces the initial Fish process, so one
`exit` ends the session.

To disable autorun, run this in Fish and open a new terminal. Do this
before uninstalling because `./setup.sh --uninstall` leaves the startup
file in place.

```fish
mv -i "$__fish_config_dir/conf.d/llmfish-autorun.fish"{,.disabled}
```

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
* The compact predictor uses up to **1,000 Fish history entries** for
  normal predictions by default. The newest 20 supply recent context,
  limited to 160 bytes each. If the predictor has no suggestion, a
  [full-history fallback](#full-history-fallback) can find older commands.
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

### Full-history fallback

With `LLMFISH_HISTORY` unset or set to `all`, llmfish can suggest the most
recent eligible command that starts with your exact, case-sensitive input.
It tries this only when the enabled models and context sources have no
suggestion. It never replaces a model prediction with an older command.

On the first miss that needs older entries, a separate worker asks Fish
to read the active saved history with `--no-config`. It builds an in-memory
prefix index and updates it with recent commands from this session.
Typing and model predictions continue during the import. The first
history suggestion can take longer, and memory use grows with the number
of eligible commands. Changing or clearing history resets the index.
Use `history merge` to pick up changes from another Fish session.

The fallback considers the full saved history without a command-count
limit. It filters out multiline commands, shell operators, common
credential markers and other risky text. Only plain ASCII commands up to
120 bytes qualify. The index is discarded on exit. To keep the normal
1,000-entry window without the full search, run `LLMFISH_HISTORY=1000 llmfish`.

### Launch settings

| Setting | Default | What it controls |
| --- | ---: | --- |
| `LLMFISH_FALLBACK` | Smart v5 | Use `0` for compact only or a GGUF path to override the fallback weights. |
| `LLMFISH_MODEL` | Unset | A GGUF path selects that model alone. Leave `LLMFISH_FALLBACK` unset when using this. |
| `LLMFISH_FALLBACK_DELAY_US` | `400` | Wait up to this many microseconds for another edit before starting v5. Range 0–10,000. |
| `LLMFISH_HISTORY` | `all` | A numeric limit from `0` to `10000` disables full-history fallback. Use `20` for recent history alone or `0` to disable history and personalization. |
| `LLMFISH_SCREEN_LINES` | `6` | Visible terminal rows to use, from 0 to 6. Screen text can include previous commands even when history is off. |
| `LLMFISH_PROJECT` | `1` | Set to `0` to skip reading project files. |
| `LLMFISH_GIT` | `1` | Set to `0` to skip Git queries. |
| `LLMFISH_PATHS` | `1` | Set to `0` to skip nested lookups. The current directory listing remains available. |
| `LLMFISH_PERSONALIZE` | `0` | Set to `1` to [learn successful commands on disk](#local-personalization). |

GGUF-only sessions use at most 20 recent commands for prediction and skip
project, Git, personalization and nested lookups. The same full-history
fallback applies after a GGUF miss.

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

Inside this session, the plugin disables native autosuggestions and leaves
Tab completion to Fish. For Fish 4.9's bundled `npm run` completion, llmfish
skips the script lookup when neither the current directory nor a parent
contains `package.json`. User and vendor completions take precedence.
User bindings can prevent particular keys
from triggering suggestions. The default Fish bindings are the primary tested
configuration. Wrapped input, some prompt themes, or unusual terminal escape
sequences can suppress or disturb the overlay. Each session has its own
working directory and shell state, so changes such as `cd` stay in that session.

## Performance

With smart fallback enabled, common suggestions appeared in **1.40 ms
median and 2.06 ms p95** in a local Fish test. Four prefixes that needed
v5 took 12.37 ms median and 15.51 ms p95. The warmed llmfish process
used about 172 MiB with both models resident and 19 MiB with compact
alone. See the [paired benchmark](model/README.md#compact-with-terllm-v5-fallback)
for the test conditions.

In a compact-only Fish test with 10,000 synthetic history entries, suggestions
using older history, project scripts, Git branches or nested paths took
**1.38 ms median and 2.02 ms p95** across 100 warm trials. Indexing the
default 1,000 entries added about 4 ms to the first prompt compared with
the 20-entry setting.

In a [test with 50,000 commands](model/README.md#full-history-fallback-timing),
the first suggestion from full history took 114 ms median with smart
fallback. Subsequent matches took 6.11 ms median, including time spent
checking v5. With v5 disabled they took 1.28 ms. History indexing runs
in the background and used about 6.5 MiB of additional resident memory
on this fixture.

The six sources improved full matches from 60 to 840 on 1,200 synthetic
cases designed to exercise them. On the broader 4,110-command replay,
the compact model still offered suggestions on 68.9% of prefixes and
completed 40.3% of commands exactly. These tests do not measure real
user acceptance. See the [evaluation and limitations](model/README.md#additional-context-evaluation)
and [per-source results](model/source-benchmark.txt).

## Smart fallback and model selection

If the compact predictor abstains, llmfish checks whether the line looks
complete before calling v5. It compares v5's proposed text with the
compact model's next-character probabilities and the current context.
It can keep a likely word completion and stop before a guessed argument.

The default build locates `.cache/terllm-v5.gguf` relative to the release
binary, so you can launch from any directory. If the file is missing
or fails to load, llmfish uses compact predictions. Run `./setup.sh` to
restore the verified weights. The older `.cache/terllm.gguf` is ignored.
The previous `./setup.sh --terllm` command remains supported.

From ordinary Fish, choose one of these launch modes. The path examples
assume the checkout is in `~/llmfish`.

```fish
llmfish
LLMFISH_FALLBACK=0 llmfish
LLMFISH_MODEL="$HOME/llmfish/.cache/terllm-v5.gguf" llmfish
```

These start smart fallback, compact only and v5 only, respectively.
To use other fallback weights, set `LLMFISH_FALLBACK` to their GGUF path.
To disable v5 for autorun, add `set -gx LLMFISH_FALLBACK 0` just before
`exec "$bin"` in `conf.d/llmfish-autorun.fish`. Remove the setting to
restore the default. Explicit GGUF paths require the standard build.

In a [paired benchmark](model/README.md#compact-with-terllm-v5-fallback)
on 5,480 incomplete commands, selective fallback offered a suggestion
85.0% of the time, compared with 81.5% for v5 and 69.1% for compact
alone. Selective fallback and v5 each completed 44.1% of lines exactly.
Among suggestions added after a compact miss, precision rose from 38.4%
to 52.9% compared with asking v5 on every miss. Both models together
require 108.59 MB of weights.

The prediction worker waits 0.4 ms for another edit before invoking
v5. This avoids starting expensive work on intermediate input during
a burst. Set `LLMFISH_FALLBACK_DELAY_US=0` to start immediately. Values up to 10,000 microseconds are supported.
If this process leaves no suggestion, the usual full-history fallback
still applies, including when the worker skipped v5.

The v5 backend keeps a quantized SmolLM2-135M fine-tune resident,
reuses a shared token prefix and generates up to 24 tokens. Standalone
v5 prepares context at the prompt. Fallback defers this until needed.
The prompt includes up to six history entries (280 bytes), two history
matches, a short directory listing and eight matching names.

## Verify

```sh
cargo test --locked --release
cargo clippy --locked --release --all-targets -- -D warnings
./tests/install.sh
python3 tests/interactive.py
python3 tests/context_pty.py
python3 tests/history_pty.py
```

The Python tests require Python 3 and pexpect, Fish 4.9 terminal query
behavior, and a completed release build. They run the actual model and Fish
with temporary homes. The first checks accepting and ignoring suggestions, edits,
history, screen context with history disabled, silent input and resizing.
Its timing probe measures warm prefix-to-PTY output and matching next keys
for `git st` and `cargo bu`. It separately times generated continuations
for `head -n 5 n` and `cat /e`. The second tests the six context sources
using a temporary Git repository, synthetic 10,000-entry history, changing
manifests and a locked preferences file. It also measures time to the first
prompt separately and requires Git at `/usr/bin/git`. The third checks
50,000 synthetic entries, blocked reads, cancellation, history changes
and numeric limits. It compares warm latency with and without full-history
fallback. Timings exclude monitor refresh.

Run `TEST_TERLLM=default python3 tests/interactive.py` to check default v5
loading, the compact-only override and full-history lookup after a skipped
decode. Use `TEST_TERLLM=1` to test v5 alone. See the
[model notes](model/README.md) to regenerate the weights or replay the
same prefixes on both engines.

## Credits

The embedded model uses examples from the [tldr-pages team and contributors](https://github.com/tldr-pages/tldr)
([CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)) and sessions
from [terllm](https://github.com/partum55/terllm) ([MIT](model/TERLLM-LICENSE)).
The [model notes](model/README.md) describe the transformations and source versions.
The [terllm v5](https://huggingface.co/partum/terllm/tree/d80936a6cea7539fe6915b6e8ff30b8a07c0756c/v5) weights by
partum run via [llama.cpp](https://github.com/ggml-org/llama.cpp) and
[llama-cpp-2](https://github.com/utilityai/llama-cpp-rs). Terminal parsing
uses [vt100](https://github.com/doy/vt100-rust).
