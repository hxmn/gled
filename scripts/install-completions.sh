#!/usr/bin/env bash
# Install gled shell completions for the current user's shell (used by `make install`).
#
#   scripts/install-completions.sh [GLED_BINARY]
#
# The shell comes from $COMPLETIONS_SHELL, else the login shell in $SHELL. Completions go where
# that shell loads them automatically; rc files are never edited (a hint is printed instead).
set -euo pipefail

bin="${1:-gled}"
shell="${COMPLETIONS_SHELL:-$(basename "${SHELL:-}")}"

say() { printf 'completions: %s\n' "$*"; }

if ! command -v "$bin" >/dev/null 2>&1 && [[ ! -x "$bin" ]]; then
    say "cannot run $bin; skipped"
    exit 0
fi

install_to() { # DIR FILE
    mkdir -p "$1"
    "$bin" completions "$shell" >"$1/$2.tmp"
    mv "$1/$2.tmp" "$1/$2"
    say "installed $shell completions to $1/$2"
}

# A user-writable directory in zsh's $fpath (as an interactive shell sees it, so frameworks such
# as oh-my-zsh count), preferring directories under $HOME that are meant for completions.
zsh_dir() {
    local dirs best="" d limit=()
    command -v timeout >/dev/null && limit=(timeout 10) # not on stock macOS
    # shellcheck disable=SC2016 # $fpath is expanded by zsh, not here
    dirs="$("${limit[@]}" zsh -ic 'print -rl -- $fpath' 2>/dev/null </dev/null || true)"
    # Then any other directory of the user's (but not inside a framework's plugins), then a
    # writable system one such as Homebrew's site-functions.
    for pattern in "$HOME/*custom/completions" "$HOME/*/completions" "$HOME/*site-functions" \
        "$HOME/.zfunc" "$HOME/*" "*site-functions"; do
        while IFS= read -r d; do
            # shellcheck disable=SC2053 # $pattern is a glob on purpose
            # A framework's custom/completions may not exist yet: it is created.
            if [[ -n "$d" && $d == $pattern && $d != */plugins/* ]] &&
                { [[ -d "$d" && -w "$d" ]] || [[ $d == */custom/completions && -w "$(dirname "$d")" ]]; }; then
                best="$d"
                break 2
            fi
        done <<<"$dirs"
    done
    printf '%s' "$best"
}

case "$shell" in
    bash)
        install_to "${BASH_COMPLETION_USER_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/bash-completion}/completions" gled
        say "open a new shell (needs the bash-completion package)"
        ;;
    zsh)
        dir="$(zsh_dir)"
        if [[ -n "$dir" ]]; then
            install_to "$dir" _gled
            say "open a new shell (exec zsh) to use them"
        else
            install_to "$HOME/.zfunc" _gled
            say "add this to ~/.zshrc before compinit (or oh-my-zsh), then exec zsh:"
            say "  fpath=(~/.zfunc \$fpath)"
        fi
        ;;
    fish)
        install_to "${XDG_CONFIG_HOME:-$HOME/.config}/fish/completions" gled.fish
        ;;
    elvish | powershell | pwsh)
        say "$shell is not installed automatically; see \`$bin completions --help\`"
        ;;
    *)
        say "unknown shell ${shell:-(none)}; set COMPLETIONS_SHELL=bash|zsh|fish to choose one"
        ;;
esac
