#!/usr/bin/env bash
# Packages a release engine for the host updater (scripts/xenia-host.py):
#   package-release.sh <tag> <target> <binary> <out-dir>
# writes <out-dir>/xenia-<tag>-<target>.tar.gz holding one directory with `xenia` (`xenia.exe` for a
# Windows target, which `xenia service update` installs), the controller
# launcher `run-controller.sh`, the updater `xenia-host.py`, LICENSE and a VERSION file. The engine
# embeds the web app. The updater relies on this layout and updates itself from it.
set -euo pipefail
if [[ $# -ne 4 ]]; then
  echo "usage: $0 <tag> <target> <binary> <out-dir>" >&2
  exit 2
fi
tag=$1 target=$2 binary=$3 out=$4
[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || { echo "tag must look like v1.2.3, got: $tag" >&2; exit 2; }
[[ "$target" =~ ^[a-z0-9_]+-[a-z0-9_]+-[a-z0-9_-]+$ ]] || { echo "unexpected target: $target" >&2; exit 2; }
[[ -x "$binary" ]] || { echo "engine not found or not executable: $binary" >&2; exit 1; }
root=$(cd "$(dirname "$0")/.." && pwd)
name="xenia-${tag}-${target}"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/$name" "$out"
engine=xenia
if [[ "$target" == *-windows-* ]]; then engine=xenia.exe; fi
cp "$binary" "$stage/$name/$engine"
chmod 755 "$stage/$name/$engine"
cp "$root/LICENSE" "$stage/$name/LICENSE"
cp "$root/scripts/run-controller.sh" "$stage/$name/run-controller.sh"
chmod 755 "$stage/$name/run-controller.sh"
if [[ -f "$root/scripts/xenia-host.py" ]]; then cp "$root/scripts/xenia-host.py" "$stage/$name/xenia-host.py"; fi
printf '%s\n' "${tag#v}" > "$stage/$name/VERSION"
tar -czf "$out/$name.tar.gz" -C "$stage" "$name"
echo "$out/$name.tar.gz"
