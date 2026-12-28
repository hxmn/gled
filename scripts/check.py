#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.15"
# dependencies = ["plumbum>=2.0,<3"]
# ///
"""Everything that must pass before a commit (AGENTS.md, Workflow step 6).

The checks don't depend on each other, so they run at the same time and all of them report.
Clippy has its own target directory, because cargo locks the one the tests build in.
"""

import os
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from plumbum import local

ROOT = Path(__file__).resolve().parent.parent
HALF_CORES = f"-j{max(1, (os.cpu_count() or 2) // 2)}"
CLIPPY = ["cargo", "clippy", HALF_CORES, "--all-targets", "--all-features", "-q", "--"]
CHECKS = {
    "fmt": ["cargo", "fmt", "--all", "--check"],
    "crate ages": ["scripts/crate-age.py", "--lock"],
    "deny": ["cargo", "deny", "check"],
    "clippy": [*CLIPPY, "-D", "warnings"],
    "test": ["cargo", "test", HALF_CORES, "--all-features", "--no-fail-fast", "-q"],
}
EXTRA_ENV = {"clippy": {"CARGO_TARGET_DIR": str(ROOT / "target/clippy")}}


def run_check(name: str) -> tuple[int, str]:
    program, *arguments = CHECKS[name]
    executable = ROOT / program if "/" in program else program
    code, stdout, stderr = local[str(executable)][arguments].run(
        retcode=None, cwd=str(ROOT), env=EXTRA_ENV.get(name, {})
    )
    return code, stdout + stderr


def main() -> int:
    failed = []
    with ThreadPoolExecutor(len(CHECKS)) as pool:
        runs = {name: pool.submit(run_check, name) for name in CHECKS}
        for name, run in runs.items():
            code, output = run.result()
            print(f"{'ok    ' if code == 0 else 'FAILED'} {name}", flush=True)
            if code != 0:
                failed.append(name)
                print(output, flush=True)
    if failed:
        print(f"failed: {', '.join(failed)}")
        return 1
    print("all checks passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
