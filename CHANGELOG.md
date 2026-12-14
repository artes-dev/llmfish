# Changelog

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
