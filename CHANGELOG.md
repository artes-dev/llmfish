# Changelog

## Unreleased

- Enable smart fallback to terllm v5 by default in Fish and the installer.
  Setup verifies the pinned weights. Use `LLMFISH_FALLBACK=0` for compact
  predictions or `./setup.sh --compact` to skip llama.cpp and the download.
- Train the compact predictor with terllm v5 completions and use the same
  pinned v5 GGUF for comparisons and local neural inference.
- Add a quantized character generator trained on 3.8 million prefix
  examples and 32,000 next-character distributions from v5.
- Add a three-way beam search with multi-word generation and contextual
  argument copying. Train the new network on 20.9 million prefix examples
  and 771,457 v5 distributions from difficult training commands.
- Score whole commands, partial keystroke savings and unwanted extensions
  with a second tree ensemble. Check the 10 MB model ceiling in tests.
- Compress the command vocabulary by storing shared prefixes once. Use
  word fragments and context-dependent thresholds when ranking completions.
- Add per-directory preferences with `LLMFISH_PERSONALIZE=1` and a
  `--forget` option to erase locally learned commands.
- Use a 1,000-command window by default and search all eligible Fish
  history in the background only after a miss. A numeric `LLMFISH_HISTORY`
  limit disables the fallback. Use `0` to disable all history input.
- Use local project manifests, Git branches and modified file hints,
  structured terminal output and lazy nested directory listings. Keep
  filesystem and Git work on a separate background thread.
- Rank opted-in preferences using the two preceding commands and skip
  locked preference snapshots.
- Keep `./setup.sh --terllm` as an alias for the default build. Set
  `LLMFISH_MODEL` to run a GGUF alone or `LLMFISH_FALLBACK` to override
  the fallback model path.
- Add reproducible training and paired replay tools for the two backends.
- Wait briefly before invoking v5 fallback so the next edit
  can cancel an intermediate miss. Compare both paths in Fish and replay.
- Use compact stop and next-character estimates to skip likely completed
  lines, check v5 alternatives and stop before uncertain arguments.
- Suppress suggestions immediately after a command separator or redirection.
- Prevent Fish's bundled `npm run` Tab completion from launching npm and
  printing a missing-manifest error outside a project.

## 0.1.0

Initial source release for x86-64 Linux. Tested with Fish 4.9.3.

- Get inline command continuations from a local, quantized shell model.
- Accept with Right Arrow or Ctrl+F. Enter runs only the edited command.
- Limit how much recent history and visible terminal output the model sees.
- Reuse predictions as you type and discard results from outdated input.
- Install or remove the opt-in Fish function without editing `config.fish`.

The plugin starts a child Fish session. Suggestions are limited to printable
ASCII text that fits the current terminal row. The first build downloads
the pinned model and Rust dependencies. Inference runs offline.
