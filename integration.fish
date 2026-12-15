# Loaded by the relay in its child Fish only. Neither the screen nor command
# text travels through argv, terminal escape sequences or a history file.
set -g __llmfish_dir "$LLMFISH_CHANNEL"
set -e LLMFISH_CHANNEL
# Load the npm guard on demand, after user and vendor completions.
set -ga fish_complete_path "$__llmfish_dir"
set -gx LLMFISH_ACTIVE 1
set -g fish_autosuggestion_enabled 0
set -g __llmfish_limit $LLMFISH_HISTORY_LIMIT
set -e LLMFISH_HISTORY_LIMIT
set -g __llmfish_recent (math "min(20, $__llmfish_limit)")
set -g __llmfish_beyond (math "$__llmfish_limit + 1")
if not set -q LLMFISH_HISTORY; or test "$LLMFISH_HISTORY" = all
    set -g __llmfish_full 1
end

function __llmfish_prompt --on-event fish_prompt
    set -l result $status
    if set -q fish_private_mode; or set -q __llmfish_executing
        printf 'X\0' >$__llmfish_dir/events
        return
    end
    if set -q __llmfish_observed
        if test "$LLMFISH_PERSONALIZE" = 1; and test $__llmfish_limit -gt 0; and test "$history[1]" = "$__llmfish_observed"
            printf 'L%s\0' "$__llmfish_observed" >$__llmfish_dir/events
        end
        set -e __llmfish_observed
    end
    set -g __llmfish_editing 1
    set -l recent
    if test $__llmfish_limit -gt 0
        for cmd in $history[1..$__llmfish_recent]
            if test (string length -- "$cmd") -le 160; and not string match -qr '[[:cntrl:]]' -- "$cmd"
                set -a recent "$cmd"
            end
        end
    end
    begin
        # Seed older commands once, then update the Rust index from the
        # small recent window. Reseed after a history switch or clear.
        if test $__llmfish_limit -gt 20; or set -q __llmfish_full
            set -l session fish
            if set -q fish_history
                set session "$fish_history"
            end
            if not set -q __llmfish_indexed; or test "$__llmfish_indexed" != "$session"; or not set -q history[21]
                # Only pass the active store's identity. Never expand the
                # entire history or run a history search on the prompt path.
                if set -q __llmfish_full; and test -n "$session"; and set -q history[$__llmfish_beyond]
                    printf 'B%s\n%s\0' "$session" "$__fish_user_data_dir"
                else
                    printf 'B\0'
                end
                if test $__llmfish_limit -gt 20; and set -q history[21]
                    printf 'H%s\0' $history[21..$__llmfish_limit]
                end
                set -g __llmfish_indexed "$session"
            end
        end
        set -l cwd "$PWD"
        if string match -qr '[[:cntrl:]]' -- "$cwd"
            set cwd .
        end
        printf 'P%s\n%s\n' $result "$cwd"
        printf '%s\n' $recent
        printf '\0'
    end >$__llmfish_dir/events
end

function __llmfish_stop --on-event fish_preexec
    if string match -qr '(^|[ ;|])history[[:space:]]+(-+)?(delete|clear|merge|d\b|c\b)' -- "$argv[1]"
        set -e __llmfish_indexed
    end
    set -g __llmfish_executing 1
    set -e __llmfish_editing
    printf 'X\0' >$__llmfish_dir/events
end

function __llmfish_done --on-event fish_postexec
    set -l result $status
    set -e __llmfish_executing
    if test "$LLMFISH_PERSONALIZE" = 1; and test $__llmfish_limit -gt 0; and not set -q fish_private_mode; and test "$result" -eq 0
        if test (string length -- "$argv[1]") -le 120; and not string match -qr '^[[:space:]]|[[:cntrl:]]' -- "$argv[1]"
            set -g __llmfish_observed "$argv[1]"
        end
    end
end

function __llmfish_line
    if not set -q __llmfish_editing; or set -q fish_private_mode; or commandline --paging-mode; or commandline --search-mode
        return 1
    end
    set -l line (commandline -b | string collect)
    set -l n (string length -- "$line")
    if test "$n" -ge 2; and test "$n" -le 240; and test (commandline -C) -eq "$n"; and not string match -qr '^[[:space:]]|[[:cntrl:]]' -- "$line"
        printf %s "$line"
        return 0
    end
    return 1
end

function __llmfish_edit
    set -l line (__llmfish_line)
    printf 'E%s\0' "$line" >$__llmfish_dir/events
end

function __llmfish_accept
    set -l line (__llmfish_line)
    if test -n "$line"
        printf 'A%s\0' "$line" >$__llmfish_dir/events
        read -lz suffix <$__llmfish_dir/reply
        if test -n "$suffix"
            commandline -i -- "$suffix"
            return
        end
    end
    commandline -f forward-char
end

# Preserve user bindings. Leave normal/visual mode and the completion pager alone.
function __llmfish_bind --on-event fish_prompt
    functions -e __llmfish_bind
    set -l mode default
    if string match -q '*vi*' -- "$fish_key_bindings"
        set mode insert
    end
    for key in '' space backspace ctrl-h right ctrl-f
        set -l existing (bind --color=never --user --silent -M $mode "$key")
        if test -n "$existing"
            if string match -q '* _autopair_backspace' -- "$existing"
                bind -M $mode "$key" _autopair_backspace __llmfish_edit
            end
            continue
        end
        switch "$key"
            case ''
                bind -M $mode '' self-insert __llmfish_edit
            case space
                bind -M $mode space self-insert expand-abbr __llmfish_edit
            case backspace ctrl-h
                bind -M $mode "$key" backward-delete-char __llmfish_edit
            case right ctrl-f
                bind -M $mode "$key" __llmfish_accept
        end
    end
end
