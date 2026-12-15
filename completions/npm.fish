# Loaded only when Fish would use its embedded npm completions. Keep the
# stock rules for subcommands, aliases, options and script descriptions.
status get-file completions/npm.fish | source

# Fish 4.9 falls back to running "npm run" when the current directory
# lacks a manifest. Outside a project its stderr corrupts the prompt.
if functions -q __fish_npm_run; and functions -q __npm_find_package_json
    functions -q __llmfish_npm_run; or functions -c __fish_npm_run __llmfish_npm_run
    function __fish_npm_run
        test -f package.json; or __npm_find_package_json >/dev/null; or return 1
        __llmfish_npm_run 2>/dev/null
    end
end
