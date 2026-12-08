#!/bin/sh
set -eu
umask 077
ROOT=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
DATA_DIR=${XENIA_DATA_DIR:-"$HOME/.local/share/xenia"}
mkdir -p "$DATA_DIR"
TOKEN_FILE="$DATA_DIR/controller-token"
if [ ! -e "$TOKEN_FILE" ]; then
  command -v openssl >/dev/null || { echo 'OpenSSL is required to generate the controller token.' >&2; exit 1; }
  (set -C; openssl rand -hex 32 > "$TOKEN_FILE") || { echo 'Could not create controller token.' >&2; exit 1; }
  echo "Created a private controller token at $TOKEN_FILE" >&2
fi
XENIA_TOKEN=$(cat "$TOKEN_FILE")
# Launch agents never carry tokens, so Monti's worker token comes from a private file;
# an explicit XENIA_MONTI_TOKEN still wins.
MONTI_TOKEN_FILE="$DATA_DIR/monti-token"
if [ -z "${XENIA_MONTI_TOKEN:-}" ] && [ -f "$MONTI_TOKEN_FILE" ]; then
  XENIA_MONTI_TOKEN=$(tr -d '\r\n' < "$MONTI_TOKEN_FILE")
  export XENIA_MONTI_TOKEN
fi
# The GitHub token for draft PRs and GitHub watching comes the same way, from
# `$DATA_DIR/github-token`; an explicit XENIA_GITHUB_TOKEN still wins.
GITHUB_TOKEN_FILE="$DATA_DIR/github-token"
if [ -z "${XENIA_GITHUB_TOKEN:-}" ] && [ -f "$GITHUB_TOKEN_FILE" ]; then
  XENIA_GITHUB_TOKEN=$(tr -d '\r\n' < "$GITHUB_TOKEN_FILE")
  export XENIA_GITHUB_TOKEN
fi
# Tailscale logins trusted for no-typing browser sign-in, one per line or comma-separated, from
# `$DATA_DIR/tailscale-logins`; an explicit XENIA_TAILSCALE_LOGINS still wins.
TAILSCALE_LOGINS_FILE="$DATA_DIR/tailscale-logins"
if [ -z "${XENIA_TAILSCALE_LOGINS:-}" ] && [ -f "$TAILSCALE_LOGINS_FILE" ]; then
  XENIA_TAILSCALE_LOGINS=$(tr '\r\n' ',,' < "$TAILSCALE_LOGINS_FILE")
  export XENIA_TAILSCALE_LOGINS
fi
XENIA_DB=${XENIA_DB:-"$DATA_DIR/controller.db"}
XENIA_LISTEN=${XENIA_LISTEN:-127.0.0.1:8080}
XENIA_ENGINE=${XENIA_ENGINE:-"$ROOT/target/release/xenia"}
export XENIA_TOKEN XENIA_DB XENIA_LISTEN
[ -x "$XENIA_ENGINE" ] || { echo 'Controller engine is missing; build it first.' >&2; exit 1; }
exec "$XENIA_ENGINE" controller
