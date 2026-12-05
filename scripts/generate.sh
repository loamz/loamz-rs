#!/usr/bin/env bash
# Generate all clients, or just the selected language.
set -euo pipefail
cd "$(dirname "$0")/.."
case "${1:-all}" in
  all) languages=(rust python typescript-fetch go) ;;
  rust|python|typescript-fetch|go) languages=("$1") ;;
  *) echo 'usage: scripts/generate.sh [all|rust|python|typescript-fetch|go]' >&2; exit 2 ;;
esac

version=7.21.0
digest=124727eacdb64fd6c9c1c3a78e353207ec1378d071bbdc15de79b0a30ed2ad6d
cache="${XDG_CACHE_HOME:-$HOME/.cache}/loamz"
jar=${OPENAPI_GENERATOR_JAR:-"$cache/openapi-generator-$version.jar"}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
if [[ ! -f "$jar" ]]; then
  mkdir -p "$(dirname "$jar")"
  curl --fail --silent --show-error --location \
    "https://repo.maven.apache.org/maven2/org/openapitools/openapi-generator-cli/$version/openapi-generator-cli-$version.jar" \
    -o "$tmp/generator.jar"
  printf '%s  %s\n' "$digest" "$tmp/generator.jar" | sha256sum --check --status
  mv "$tmp/generator.jar" "$jar"
fi
printf '%s  %s\n' "$digest" "$jar" | sha256sum --check --status

for area in agents data; do
  spec_version=v1
  [[ "$area" != agents ]] || spec_version=next
  source="contracts/$area/$spec_version"
  printf '%s  %s\n' "$(cat "$source/SHA256")" "$source/openapi.yaml" | sha256sum --check
  python3 scripts/prepare-openapi.py contract "$source/openapi.yaml" "$tmp/$area.json"
  for language in "${languages[@]}"; do
    out="$tmp/$language/$area"
    git_repo=loamz-rs
    options=(--additional-properties "packageName=loamz_$area,hideGenerationTimestamp=true")
    if [[ "$language" == rust ]]; then
      python3 scripts/prepare-openapi.py rust "$jar" "$tmp/rust-templates"
      options+=(-t "$tmp/rust-templates")
    elif [[ "$language" == typescript-fetch ]]; then
      options=(--additional-properties "npmName=@loamz/$area,npmVersion=0.0.1,hideGenerationTimestamp=true")
    elif [[ "$language" == go ]]; then
      git_repo="loamz-rs/generated/go/$area"
      options=(--additional-properties "packageName=loamz_$area,enumClassPrefix=true,hideGenerationTimestamp=true")
      # Go puts constructors and types in the same namespace.
      if [[ "$area" == agents ]]; then
        options+=(--model-name-mappings NewMcpConnection=McpConnectionInput)
      else
        mappings=(
          NewPerson=PersonInput
          NewStorageCredential=StorageCredentialInput
          NewStorageLocation=StorageLocationInput
          NewTableColumn=TableColumnInput
          NewAlert=AlertInput
          NewGatewayEndpoint=GatewayEndpointInput
          NewGatewaySecret=GatewaySecretInput
        )
        options+=(--model-name-mappings "$(IFS=,; echo "${mappings[*]}")")
      fi
    fi
    if ! java -Xmx2g -jar "$jar" generate -g "$language" \
      -i "$tmp/$area.json" -o "$out" \
      --global-property 'apis,models,supportingFiles,apiDocs=false,modelDocs=false,apiTests=false,modelTests=false' \
      --git-user-id loamz --git-repo-id "$git_repo" \
      "${options[@]}" > "$tmp/generator.log" 2>&1; then
      tail -n 60 "$tmp/generator.log" >&2
      exit 1
    fi
    echo "Generated $area ($language)"
  done
done

for language in "${languages[@]}"; do
  for area in agents data; do
    if [[ "$language" == rust ]]; then
      dest="crates/loamz-$area/src/generated"
      rm -rf "$dest"
      mkdir -p "$dest"
      cp -r "$tmp/$language/$area/src/"{apis,models} "$dest/"
      # Remove trailing blanks from upstream comment templates before rustfmt.
      find "$dest" -name '*.rs' -exec sed -i 's/[[:blank:]]*$//' {} +
    else
      dest="generated/$language/$area"
      rm -rf "$dest"
      mkdir -p "$dest"
      cp -r "$tmp/$language/$area/." "$dest/"
      digest=$(cd "$dest" && find . -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum)
      printf '%s  %s/%s\n' "${digest%% *}" "$language" "$area" >> "$tmp/fingerprints"
    fi
  done
done

if [[ " ${languages[*]} " == *" rust "* ]]; then
  cargo fmt --all
fi

# The non-Rust source is generated on demand. Check in its deterministic fingerprints.
if [[ "${1:-all}" == all ]]; then
  cp "$tmp/fingerprints" contracts/GENERATED_SHA256
fi
