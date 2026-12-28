#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.15"
# dependencies = ["plumbum>=2.0,<3"]
# ///
"""Install gled shell completions for the current user's shell (used by `make install`).

scripts/install-completions.py [GLED_BINARY]

The shell comes from $COMPLETIONS_SHELL, else the login shell in $SHELL. Completions go where
that shell loads them automatically; rc files are never edited (a hint is printed instead).
"""

import os
import sys
from fnmatch import fnmatchcase
from pathlib import Path

from plumbum import CommandNotFound, ProcessExecutionError, ProcessTimedOut, local

HOME = Path.home()
ZSH_PATTERNS = [
    f"{HOME}/*custom/completions",
    f"{HOME}/*/completions",
    f"{HOME}/*site-functions",
    f"{HOME}/.zfunc",
    f"{HOME}/*",
    "*site-functions",
]


def say(text: str) -> None:
    print(f"completions: {text}")


def env_dir(variable: str, default: Path) -> Path:
    return Path(os.environ.get(variable) or default)


def install(binary: str, shell: str, directory: Path, name: str) -> None:
    text = local[binary]("completions", shell)
    directory.mkdir(parents=True, exist_ok=True)
    partial = directory / f"{name}.tmp"
    partial.write_text(text)
    partial.replace(directory / name)
    say(f"installed {shell} completions to {directory / name}")


def can_hold_completions(directory: Path) -> bool:
    """A framework's custom/completions may not exist yet: installing creates it."""
    if directory.is_dir():
        return os.access(directory, os.W_OK)
    is_custom = directory.match("custom/completions")
    return is_custom and os.access(directory.parent, os.W_OK)


def zsh_dir() -> Path | None:
    """A writable directory in the $fpath of an interactive zsh, best match first."""
    try:
        _, stdout, _ = local["zsh"]["-ic", "print -rl -- $fpath"].run(
            retcode=None, stdin=open(os.devnull), timeout=10
        )
    except (CommandNotFound, ProcessTimedOut):
        return None
    entries = [line for line in stdout.splitlines() if line and "/plugins/" not in line]
    for pattern in ZSH_PATTERNS:
        for entry in entries:
            if fnmatchcase(entry, pattern) and can_hold_completions(Path(entry)):
                return Path(entry)
    return None


def main() -> int:
    binary = sys.argv[1] if len(sys.argv) > 1 else "gled"
    shell = os.environ.get("COMPLETIONS_SHELL") or Path(os.environ.get("SHELL", "")).name
    try:
        local[binary]
    except CommandNotFound:
        say(f"cannot run {binary}; skipped")
        return 0
    try:
        match shell:
            case "bash":
                data = env_dir("XDG_DATA_HOME", HOME / ".local/share")
                base = env_dir("BASH_COMPLETION_USER_DIR", data / "bash-completion")
                install(binary, shell, base / "completions", "gled")
                say("open a new shell (needs the bash-completion package)")
            case "zsh":
                if directory := zsh_dir():
                    install(binary, shell, directory, "_gled")
                    say("open a new shell (exec zsh) to use them")
                else:
                    install(binary, shell, HOME / ".zfunc", "_gled")
                    say("add this to ~/.zshrc before compinit (or oh-my-zsh), then exec zsh:")
                    say("  fpath=(~/.zfunc $fpath)")
            case "fish":
                config = env_dir("XDG_CONFIG_HOME", HOME / ".config")
                install(binary, shell, config / "fish/completions", "gled.fish")
            case "elvish" | "powershell" | "pwsh":
                say(f"{shell} is not installed automatically; see `{binary} completions --help`")
            case _:
                say(f"unknown shell {shell or '(none)'}; set COMPLETIONS_SHELL=bash|zsh|fish")
    except ProcessExecutionError as error:
        say(f"{binary} failed: {error.stderr.strip()}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
