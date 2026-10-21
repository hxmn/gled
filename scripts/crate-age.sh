#!/usr/bin/env bash
# Show the newest releases of crates on crates.io with their age, and pick the newest
# release that satisfies the 14-day freshness policy (ADR-0013).
#
# Usage: scripts/crate-age.sh <crate> [<crate>...]
set -euo pipefail
MIN_DAYS=${MIN_DAYS:-14}
now=$(date -u +%s)
for crate in "$@"; do
  json=$(curl -fsSL -A "gled-dev (crate-age.sh)" "https://crates.io/api/v1/crates/${crate}/versions?per_page=15")
  echo "== ${crate}"
  pick=""
  while IFS=$'\t' read -r num created yanked; do
    [ "$yanked" = "true" ] && continue
    case "$num" in *-*) continue ;; esac # skip pre-releases
    ts=$(date -u -d "$created" +%s)
    age=$(( (now - ts) / 86400 ))
    mark=""
    if [ "$age" -lt "$MIN_DAYS" ]; then mark=" (too fresh)"; elif [ -z "$pick" ]; then pick=$num; mark=" <= pick"; fi
    printf '  %-12s %4sd%s\n' "$num" "$age" "$mark"
  done < <(echo "$json" | jq -r '.versions[] | [.num, .created_at, (.yanked|tostring)] | @tsv' | head -8)
done
