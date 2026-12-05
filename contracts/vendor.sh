#!/usr/bin/env bash
# Copy a committed contract, recording the exact tree it came from.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
case "${1:-}" in
  agents) area=agents; version=next ;;
  data) area=data; version=v1 ;;
  *) echo 'usage: contracts/vendor.sh agents|data' >&2; exit 2 ;;
esac
repo=${ENGINE_REPO:-"$root/../loamz-$area"}
commit=$(git -C "$repo" rev-parse HEAD)
dest="$root/contracts/$area/$version"
tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
git -C "$repo" show "$commit:specs/$area/$version/openapi.yaml" > "$tmp"
mkdir -p "$dest"
cp "$tmp" "$dest/openapi.yaml"
printf '%s\n' "$commit" > "$dest/COMMIT"
sha256sum "$dest/openapi.yaml" | cut -d' ' -f1 > "$dest/SHA256"
