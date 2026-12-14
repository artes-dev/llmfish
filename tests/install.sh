#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'if [[ -d $tmp ]]; then find "$tmp" -depth -delete; fi' EXIT
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export HOME="$tmp" XDG_DATA_HOME="$tmp/data" XDG_CONFIG_HOME="$tmp/config with spaces" XDG_CACHE_HOME="$tmp/cache"
unset LLMFISH_ACTIVE fish_private_mode
link="$XDG_CONFIG_HOME/fish/functions/llmfish.fish"
./setup.sh --install
./setup.sh --install
[[ -L $link && $link -ef functions/llmfish.fish ]]
[[ $(fish -c 'llmfish --version') == "$(./target/release/llmfish --version)" ]]
if fish --private -c 'llmfish --version' 2>"$tmp/err"; then
    echo "Unexpected launch in private mode" >&2
    exit 1
fi
grep -q 'disabled in private mode' "$tmp/err"
./setup.sh --uninstall
[[ ! -L $link && ! -e $link ]]
echo 'existing function' > "$link"
if ./setup.sh --install 2>"$tmp/err"; then
    echo "Unexpected installation over an existing file" >&2
    exit 1
fi
grep -q 'Refusing to overwrite' "$tmp/err"
./setup.sh --uninstall
[[ $(cat "$link") == 'existing function' ]]
echo 'PASS  install, reinstall, version, private mode, uninstall and conflict handling'
