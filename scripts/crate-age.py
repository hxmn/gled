#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.15"
# dependencies = ["plumbum>=2.0,<3"]
# ///
"""Crate freshness checks for the 14-day policy (ADR-0013).

scripts/crate-age.py CRATE...  newest releases with their age, and the newest acceptable pick
scripts/crate-age.py --lock    ages of the direct dependencies resolved in Cargo.lock;
                               exits 1 if any is younger than MIN_DAYS (default 14)

Release dates never change, so they are cached in target/crate-ages.json.

SECURITY_FIXES lists the exceptions to the rule: (name, version) -> advisory. An entry only
matters while that release is younger than MIN_DAYS; delete it afterwards.
"""

import json
import os
import sys
import urllib.request
from datetime import UTC, datetime
from pathlib import Path

from plumbum import local

ROOT = Path(__file__).resolve().parent.parent
CACHE = ROOT / "target/crate-ages.json"
MIN_DAYS = int(os.environ.get("MIN_DAYS", "14"))
SECURITY_FIXES: dict[tuple[str, str], str] = {}
SHOWN_RELEASES = 8


def fetch_crate(path: str) -> dict:
    request = urllib.request.Request(
        f"https://crates.io/api/v1/crates/{path}",
        headers={"User-Agent": "crate-age-script/1.0"},
    )
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


def days_since(created: str) -> int:
    return (datetime.now(UTC) - datetime.fromisoformat(created)).days


def direct_dependencies() -> list[tuple[str, str]]:
    with local.cwd(ROOT):
        text = local["cargo"]("metadata", "--format-version", "1", "--locked")
    metadata = json.loads(text)
    packages = {package["id"]: package for package in metadata["packages"]}
    root = metadata["resolve"]["root"]
    node = next(node for node in metadata["resolve"]["nodes"] if node["id"] == root)
    dependencies = (packages[dependency["pkg"]] for dependency in node["deps"])
    return sorted({(d["name"], d["version"]) for d in dependencies if d["source"]})


def check_lock() -> bool:
    cache = json.loads(CACHE.read_text()) if CACHE.exists() else {}
    all_old = True
    for name, version in direct_dependencies():
        key = f"{name}/{version}"
        if key not in cache:
            cache[key] = fetch_crate(key)["version"]["created_at"]
        age = days_since(cache[key])
        mark = ""
        if age < MIN_DAYS:
            if advisory := SECURITY_FIXES.get((name, version)):
                mark = f"  (security fix {advisory}, allowed)"
            else:
                mark = "  <-- too fresh"
                all_old = False
        print(f"{name:<24} {version:<22} {age:>4}d{mark}")
    CACHE.parent.mkdir(exist_ok=True)
    CACHE.write_text(json.dumps(cache, indent=1, sort_keys=True))
    return all_old


def print_releases(crate: str) -> None:
    print(f"== {crate}")
    picked = False
    for release in fetch_crate(f"{crate}/versions?per_page=15")["versions"][:SHOWN_RELEASES]:
        version = release["num"]
        if release["yanked"] or "-" in version.split("+")[0]:
            continue
        age = days_since(release["created_at"])
        mark = ""
        if age < MIN_DAYS:
            mark = " (too fresh)"
        elif not picked:
            picked = True
            mark = " <= pick"
        print(f"  {version:<24} {age:>4}d{mark}")


def main() -> int:
    arguments = sys.argv[1:]
    if not arguments:
        print(__doc__, file=sys.stderr)
        return 2
    if arguments == ["--lock"]:
        return 0 if check_lock() else 1
    for crate in arguments:
        print_releases(crate)
    return 0


if __name__ == "__main__":
    sys.exit(main())
