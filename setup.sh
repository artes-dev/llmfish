#!/usr/bin/env bash
set -euo pipefail
cd -P "$(dirname "$0")"
dest="${XDG_CONFIG_HOME:-$HOME/.config}/fish/functions"
link="$dest/llmfish.fish"
source_file="$PWD/functions/llmfish.fish"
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
    *) echo "Usage: ./setup.sh [--install | --uninstall]" >&2; exit 2 ;;
esac

for tool in fish cargo cmake curl sha256sum; do
    command -v "$tool" >/dev/null || { echo "Missing prerequisite: $tool" >&2; exit 1; }
done
fish -n integration.fish
fish -n functions/llmfish.fish

mkdir -p .cache
model=.cache/terllm.gguf
digest=a7d77c2ec32e40fc7c389582431362fd6af9b742b57a38a229a2e81f84a3a516
url=https://huggingface.co/partum/terllm/resolve/d80936a6cea7539fe6915b6e8ff30b8a07c0756c/v3/terllm-v3-q4_k_m.gguf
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

cargo build --locked --release --target-dir "$PWD/target"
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
