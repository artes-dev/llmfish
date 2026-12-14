# Loaded by the relay in its child Fish only. Neither the screen nor command
# text travels through argv, terminal escape sequences or a history file.
set -g __llmfish_dir "$LLMFISH_CHANNEL"
set -e LLMFISH_CHANNEL
set -gx LLMFISH_ACTIVE 1
set -g fish_autosuggestion_enabled 0

function __llmfish_prompt --on-event fish_prompt
    set -l result $status
    if set -q fish_private_mode; or set -q __llmfish_executing
        printf 'X\0' >$__llmfish_dir/events
        return
    end
    set -g __llmfish_editing 1
    set -l recent
    if test "$LLMFISH_HISTORY" != 0
        for cmd in $history[1..20]
            if test (string length -- "$cmd") -le 160; and not string match -qr '[[:cntrl:]]' -- "$cmd"
                set -a recent "$cmd"
            end
        end
    end
    begin
        printf 'P%s\n%s\n' $result (string replace -ra '[[:cntrl:]]' '?' -- "$PWD" | string collect)
        printf '%s\n' $recent
        printf '\0'
    end >$__llmfish_dir/events
end

function __llmfish_stop --on-event fish_preexec
    set -g __llmfish_executing 1
    set -e __llmfish_editing
    printf 'X\0' >$__llmfish_dir/events
end

function __llmfish_done --on-event fish_postexec
    set -e __llmfish_executing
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
