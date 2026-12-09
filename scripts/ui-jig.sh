#!/usr/bin/env bash
# Pinned development tools. Generated assets are committed; app builds need no Go.
set -euo pipefail
cd "$(dirname "$0")/.."
root="$PWD"
bin="$root/.tools/ui-jig/bin"
versions=(airframe@v0.17.0 starboard@v0.5.0 gantry@v0.11.0)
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
    # The fidelity gate needs fresh captures, so it runs in `fidelity` below.
    "$bin/gantry" sweep --gate ui-contract
    ;;
  fidelity)
    # Captures the web screens that have comps from a throwaway controller into a scratch pass,
    # compares each with its comp (gantry fidelity), then removes the pass and its frames, so the
    # check leaves the tree as it found it. Needs target/debug/xenia and Playwright's Chromium.
    export PATH="$bin:$PATH"
    content=docs/design
    snapshot="$(mktemp -d)"
    records() { find "$content/passes" "$content/evidence" -type f 2>/dev/null | sort || true; }
    records >"$snapshot/before"
    if [[ -f "$content/evidence/manifest.yaml" ]]; then cp "$content/evidence/manifest.yaml" "$snapshot/manifest.yaml"; fi
    restore() {
      records | comm -13 "$snapshot/before" - | xargs -r rm -f
      if [[ -f "$snapshot/manifest.yaml" ]]; then cp "$snapshot/manifest.yaml" "$content/evidence/manifest.yaml"; fi
      rm -rf "$snapshot"
    }
    trap restore EXIT
    created="$(gantry new pass --title "Fidelity check" fidelity-check)"
    pass="$(printf '%s\n' "$created" | sed -n 's#^wrote .*/passes/\([0-9]*\)-.*#\1#p' | head -n1)"
    [[ -n "$pass" ]] || { echo "could not read the pass id from: $created" >&2; exit 2; }
    # Only screens with a comp: the rest of the controller has no board to be compared with.
    starboard capture --pass "$pass" workspace.node-inventory workspace.node-queues workspace.node-terminal
    gantry fidelity --pass "$pass"
    ;;
  *) echo "Usage: bash scripts/ui-jig.sh install|generate|check|fidelity" >&2; exit 2 ;;
esac
