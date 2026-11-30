#!/usr/bin/env bash
# Crate freshness checks for the 14-day policy (ADR-0013).
#
#   scripts/crate-age.sh <crate>...   newest releases with their age, and the newest acceptable pick
#   scripts/crate-age.sh --lock       ages of the direct dependencies resolved in Cargo.lock;
#                                     exits 1 if any is younger than MIN_DAYS (default 14)
set -euo pipefail
MIN_DAYS=${MIN_DAYS:-14}
UA="gled-dev (scripts/crate-age.sh)"
# Security-fix exceptions to the 14-day rule (ADR-0013): "name version advisory". An entry only
# matters while that release is younger than MIN_DAYS; delete it afterwards.
SECURITY_FIXES=(
  "url 2.5.9 RUSTSEC-2026-0592"
)
now=$(date -u +%s)

age_days() { echo $(( (now - $(date -u -d "$1" +%s)) / 86400 )); }

if [ "${1:-}" = "--lock" ]; then
  status=0
  while IFS=$'\t' read -r name version; do
    created=$(curl -fsSL -A "$UA" "https://crates.io/api/v1/crates/${name}/${version}" | jq -r '.version.created_at')
    age=$(age_days "$created")
    mark=""
    if [ "$age" -lt "$MIN_DAYS" ]; then
      fix=""
      for e in "${SECURITY_FIXES[@]}"; do
        read -r fname fversion fid <<<"$e"
        if [ "$fname" = "$name" ] && [ "$fversion" = "$version" ]; then fix=$fid; fi
      done
      if [ -n "$fix" ]; then mark="  (security fix $fix, allowed)"; else mark="  <-- too fresh"; status=1; fi
    fi
    printf '%-24s %-22s %4sd%s\n' "$name" "$version" "$age" "$mark"
  done < <(cargo metadata --format-version 1 --locked 2>/dev/null | jq -r '
      .resolve.root as $root
      | (.packages | map({key: .id, value: .}) | from_entries) as $pkgs
      | .resolve.nodes[] | select(.id == $root) | .deps[] | $pkgs[.pkg]
      | select(.source != null) | [.name, .version] | @tsv' | sort -u)
  exit $status
fi

for crate in "$@"; do
  json=$(curl -fsSL -A "$UA" "https://crates.io/api/v1/crates/${crate}/versions?per_page=15")
  echo "== ${crate}"
  pick=""
  while IFS=$'\t' read -r num created yanked; do
    [ "$yanked" = "true" ] && continue
    case "${num%%+*}" in *-*) continue ;; esac # skip pre-releases (ignore +build metadata)
    age=$(age_days "$created")
    mark=""
    if [ "$age" -lt "$MIN_DAYS" ]; then mark=" (too fresh)"; elif [ -z "$pick" ]; then pick=$num; mark=" <= pick"; fi
    printf '  %-24s %4sd%s\n' "$num" "$age" "$mark"
  done < <(echo "$json" | jq -r '.versions[] | [.num, .created_at, (.yanked|tostring)] | @tsv' | head -8)
done
