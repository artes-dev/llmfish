#!/usr/bin/env bash
set -euo pipefail
cd -P "$(dirname "$0")"
dest="${XDG_CONFIG_HOME:-$HOME/.config}/fish/functions"
link="$dest/llmfish.fish"
source_file="$PWD/functions/llmfish.fish"
mode=smart
case "${1:-}" in
    --compact) mode=compact; shift ;;
    --terllm) shift ;; # Compatibility with earlier installs.
esac

usage() {
    echo "Usage: ./setup.sh [--compact | --terllm] [--install | --uninstall]" >&2
    exit 2
}
(( $# <= 1 )) || usage

case "${1:-}" in
    "") ;;
    --install)
        if [[ -e $link || -L $link ]] && ! [[ -L $link && $link -ef $source_file ]]; then
            echo "Refusing to overwrite $link" >&2
            exit 1
        fi ;;
    --uninstall)
        if [[ -L $link && $link -ef $source_file ]]; then
            unlink "$link"
            echo "Removed $link. Restart Fish to unload the function."
        else
            echo "No symlink to this checkout at $link. Nothing changed."
        fi
        exit 0 ;;
    *) usage ;;
esac

tools=(fish cargo)
features=()
if [[ $mode == smart ]]; then
    tools+=(cmake curl sha256sum)
else
    features=(--no-default-features)
fi
for tool in "${tools[@]}"; do
    command -v "$tool" >/dev/null || { echo "Missing prerequisite: $tool" >&2; exit 1; }
done
fish -n integration.fish
fish -n completions/npm.fish
fish -n functions/llmfish.fish

if [[ $mode == smart ]]; then
    mkdir -p .cache
    read -r digest model < model/teacher.sha256
    url=https://huggingface.co/partum/terllm/resolve/d80936a6cea7539fe6915b6e8ff30b8a07c0756c/v5/terllm-v5-q4_k_m.gguf
    verify() {
        printf '%s  %s\n' "$digest" "$1" | sha256sum --check --status
    }
    if ! [[ -f $model ]] || ! verify "$model"; then
        tmp=$(mktemp .cache/download.XXXXXXXX)
        trap 'if [[ -f $tmp ]]; then unlink "$tmp"; fi' EXIT
        curl --fail --location --retry 3 --proto '=https' --output "$tmp" "$url"
        verify "$tmp" || { echo 'Model checksum mismatch' >&2; exit 1; }
        mv -T "$tmp" "$model"
    fi
fi

cargo build --locked --release --target-dir "$PWD/target" "${features[@]}"
./target/release/llmfish --version
if [[ ${1:-} == --install ]]; then
    mkdir -p "$dest"
    if [[ ! -L $link ]]; then
        ln -sT "$source_file" "$link"
    fi
    echo "Run llmfish from Fish to start. Type exit to leave."
else
    echo "Run ./target/release/llmfish to start. Type exit to leave."
fi
if [[ $mode == smart ]]; then
    echo "Smart fallback is enabled by default. Set LLMFISH_FALLBACK=0 for compact-only predictions."
else
    echo "Compact-only build. Run ./setup.sh for smart fallback to terllm v5."
fi
