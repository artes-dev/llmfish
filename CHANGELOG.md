# Changelog

## Unreleased

- Embed a compact command predictor in the default binary. Setup no longer
  downloads a model or builds llama.cpp unless requested.
- Train the compact predictor with terllm v5 completions and use the same
  pinned v5 GGUF for comparisons and optional neural inference.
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
- Index up to 1,000 Fish commands by default, configurable up to 10,000.
  Keep the recent 20 alone with `LLMFISH_HISTORY=20`.
- Use local project manifests, Git branches and modified file hints,
  structured terminal output and lazy nested directory listings. Keep
  filesystem and Git work on a separate background thread.
- Rank opted-in preferences using the two preceding commands and skip
  locked preference snapshots.
- Keep the GGUF backend available with `./setup.sh --terllm` and
  an explicit `LLMFISH_MODEL` path. Use `LLMFISH_FALLBACK` for compact
  predictions with neural fallback.
- Add reproducible training and paired replay tools for the two backends.
- Suppress suggestions immediately after a command separator or redirection.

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
