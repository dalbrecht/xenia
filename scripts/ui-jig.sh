#!/usr/bin/env bash
# Pinned development tools. Generated assets are committed; app builds need no Go.
set -euo pipefail
cd "$(dirname "$0")/.."
root="$PWD"
bin="$root/.tools/ui-jig/bin"
versions=(airframe@v0.15.1 starboard@v0.3.2 gantry@v0.10.1)
if [[ "${1:-check}" == install ]]; then
  mkdir -p "$bin"
  for spec in "${versions[@]}"; do
    name="${spec%@*}"
    GOBIN="$bin" go install "github.com/c65llc/$name/cmd/$spec"
  done
  exit
fi
# Airframe 0.15.1 reports 'dev' when installed with go install; use build metadata.
for spec in "${versions[@]}"; do
  name="${spec%@*}"
  if [[ ! -x "$bin/$name" ]] || ! go version -m "$bin/$name" | awk -v module="github.com/c65llc/$name" -v version="${spec#*@}" '$1=="mod" && $2==module && $3==version {found=1} END {exit !found}'; then
    echo "Missing or wrong $spec; run npm run ui:install" >&2
    exit 1
  fi
done
case "${1:-check}" in
  generate)
    "$bin/airframe" fmt
    "$bin/airframe" build
    python3 scripts/generate-wpf-tokens.py
    "$bin/starboard" fmt
    "$bin/starboard" generate
    "$bin/gantry" fmt
    "$bin/gantry" generate
    ;;
  check)
    "$bin/airframe" fmt --check
    "$bin/airframe" lint --strict
    "$bin/airframe" build --check
    python3 scripts/generate-wpf-tokens.py --check
    "$bin/starboard" fmt --check
    "$bin/starboard" lint --strict
    "$bin/starboard" generate --check
    "$bin/gantry" fmt --check
    "$bin/gantry" lint --strict
    "$bin/gantry" generate --check
    "$bin/gantry" sweep
    ;;
  *) echo "Usage: bash scripts/ui-jig.sh install|generate|check" >&2; exit 2 ;;
esac
