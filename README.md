# llmfish

An opt-in Fish plugin for local, inline command suggestions. Run `llmfish` in
Fish, type `git sta`, and look for a gray `tus`. Press **Right** or **Ctrl+F**
to insert the displayed text. **Enter** runs only what's in the editor.
Keep typing to ignore the suggestion. Type `exit` to return to the parent Fish.

## Install on Linux

Tested on x86-64 Linux with Fish 4.9.3. Building requires recent stable Rust
and Cargo, CMake, a C++ compiler, Clang with libclang, Bash, curl and GNU
coreutils. The CPU backend runs without a GPU, Python, Ollama or a server.

```sh
git clone https://github.com/artes-dev/llmfish.git
cd llmfish
./setup.sh --install
```

Setup verifies the pinned 105 MB [terllm v3 Q4_K_M](https://huggingface.co/partum/terllm)
download against its SHA-256, compiles the release binary, and symlinks one
autoload function into the Fish configuration directory. It leaves
`config.fish` alone and refuses to replace an unrelated function. Keep this
checkout at its installed path. Run setup again after changing the code.

To try without installing the function, run `./setup.sh` and then
`./target/release/llmfish`. Run `llmfish --version` to check the installed
build. To uninstall, run `./setup.sh --uninstall` from this checkout and
restart Fish. This removes only this checkout’s symlink. The model stays
in `.cache/terllm.gguf` and the compiled files stay under `target/`.

## Try a model-only suggestion

Start a fresh session from ordinary Fish with history and screen input disabled.

```fish
LLMFISH_HISTORY=0 LLMFISH_SCREEN_LINES=0 llmfish
```

Inside that session, `echo $fish_autosuggestion_enabled` should print `0`.
Type `cargo bu` and pause. A gray `ild` is a model prediction. The exact
suggestion can vary with directory contents. Use `exit` before starting
another session.

## Context and privacy

After setup, inference runs entirely in the local process. The plugin sends
no prompts over the network, keeps no transcript, and does no training.
It uses a private directory containing two named pipes, removed on normal
exit. Fish's own history settings still apply.

* Fish reports the single-line buffer at the end of a line, starting at two
  characters and capped at 240 bytes. The plugin skips leading-space input,
  search, the pager, and input during commands such as `read -s`. The launcher
  refuses private Fish sessions.
* Up to 20 recent Fish commands supply up to six recent entries (280 bytes
  of command text) and two prefix matches. Long unique matches can be
  completed directly from history.
* At each prompt the model gets up to six recent visible terminal rows
  (240 bytes of text) from this session. This can include earlier commands,
  prompts and output. No scrollback, other panes or pre-launch screen is read.
  A terminal parser tracks visible cells in memory, including when the model's
  screen input is disabled.
* The model also gets the working directory, a short list of non-hidden
  names and up to eight matching names for the current word. The plugin
  doesn't open files to read their contents.
* Common credential markers and model delimiters are filtered. This is
  best effort. Secrets visible on screen or in history may still reach the
  local model. Exit the session before sensitive work.

Limit context when launching from Fish. The values below are also the defaults.
Set either to zero to omit that source. Disabling history alone still allows
visible commands to appear via the screen.

```fish
LLMFISH_HISTORY=20 LLMFISH_SCREEN_LINES=6 llmfish
```

## How it works

The Fish function starts a child Fish in a pseudo-terminal. The child loads
`integration.fish`, embedded at build time. Its editing bindings report the
actual command buffer to a Rust relay. The relay uses a VT screen model to
draw the suggestion outside the editable buffer and checks the prefix again
on acceptance. Only printable ASCII suffixes that fit the row are shown.
Suggestions containing control characters, command separators, redirections
or substitutions are rejected. Review the resulting command before running it.

A worker keeps [the shell-completion fine-tune of SmolLM2-135M](https://huggingface.co/partum/terllm)
resident using llama.cpp. It precomputes prompt context, reuses the shared
token prefix, cancels outdated predictions, and generates up to 24 tokens.
Typing through an existing suggestion reuses its remaining text immediately.
The model can guess wrong, stop partway through a command, or offer nothing.

Inside this session, the plugin disables native autosuggestions and preserves
Tab completion. User bindings take precedence and can prevent particular keys
from triggering suggestions. The default Fish bindings are the primary tested
configuration. Wrapped input, some prompt themes, or unusual terminal escape
sequences can suppress or disturb the overlay. Each session has its own
working directory and shell state, so changes such as `cd` stay in that session.

## Verify

```sh
cargo test --locked --release
cargo clippy --locked --release --all-targets -- -D warnings
./tests/install.sh
python3 tests/interactive.py
```

The last command requires Python 3 and pexpect, Fish 4.9 terminal query
behavior, and a completed release build. It runs the actual model and Fish
with a temporary home. It checks accepting and ignoring suggestions, edits,
history, screen context with history disabled, silent input and resizing.
Its timing probe measures warm prefix-to-PTY output and matching next keys
for `git st` and `cargo bu`. It excludes cold startup and monitor refresh.

## Credits

llmfish runs [terllm v3](https://huggingface.co/partum/terllm) by partum,
a quantized fine-tune of SmolLM2-135M, via
[llama.cpp](https://github.com/ggml-org/llama.cpp) and
[llama-cpp-2](https://github.com/utilityai/llama-cpp-rs).
The model is downloaded separately. See the model card for its Apache-2.0
license, training data credits and evaluation limits. Terminal parsing uses
[vt100](https://github.com/doy/vt100-rust).
