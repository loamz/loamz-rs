#!/usr/bin/env bash
# Copy the Agents contract from the engine repo, recording the commit and checksum.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
repo=${ENGINE_REPO:-"$root/../loamz-agents"}
ref=${ENGINE_REF:-main}
commit=$(git -C "$repo" rev-parse "$ref")
dest="$root/contracts/agents/v1"
mkdir -p "$dest"
git -C "$repo" show "$commit:specs/agents/v1/openapi.yaml" > "$dest/openapi.yaml"
printf '%s\n' "$commit" > "$dest/COMMIT"
sha256sum "$dest/openapi.yaml" | cut -d' ' -f1 > "$dest/SHA256"
