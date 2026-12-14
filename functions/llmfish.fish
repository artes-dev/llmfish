function llmfish --description 'Start a Fish session with local shell-model suggestions'
    if set -q fish_private_mode
        echo 'llmfish is disabled in private mode.' >&2
        return 1
    end
    if set -q LLMFISH_ACTIVE
        echo 'Already inside llmfish. Type exit to leave.' >&2
        return 1
    end
    set -l root (path dirname (path dirname (path resolve (status filename))))
    if not test -x "$root/target/release/llmfish"
        echo "Run $root/setup.sh first." >&2
        return 1
    end
    set -lx LLMFISH_FISH (status fish-path)
    command "$root/target/release/llmfish" $argv
end
