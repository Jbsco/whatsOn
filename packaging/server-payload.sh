#!/usr/bin/env bash
#
# whatsOn — assemble the server release tarball from an existing build.
#
#   packaging/server-payload.sh <version> <outdir>
#
# Needs target/release/whatson and the dx web dist (the release workflow and
# deploy.sh build both). The tarball is flat, as a release directory is:
#   whatson                 server binary
#   web/                    frontend
#   share/systemd/          the three units, as packaging/ ships them
#   share/whatson/          example channels.yaml
#   share/licenses/         licence text
# The share/ tree lets a package (packaging/aur) install everything from
# release assets alone. Beside the tarball goes a .sha256 file for it and
# for every other artifact already in <outdir>.
set -euo pipefail

VERSION="${1:?usage: server-payload.sh <version> <outdir>}"
OUT="${2:?usage: server-payload.sh <version> <outdir>}"
REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_DIR"

BIN=target/release/whatson
WEB=target/dx/whatson-web/release/web/public
[ -x "$BIN" ] || { echo "ERROR: $BIN not built"; exit 1; }
[ -f "$WEB/index.html" ] || { echo "ERROR: web dist not found at $WEB"; exit 1; }

mkdir -p "$OUT"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
install -m 0755 "$BIN" "$STAGE/whatson"
cp -r "$WEB" "$STAGE/web"
install -Dm 0644 -t "$STAGE/share/systemd" \
    packaging/whatson.service packaging/whatson-index.service packaging/whatson-index.timer
install -Dm 0644 config/channels.yaml "$STAGE/share/whatson/channels.yaml"
install -Dm 0644 LICENSE "$STAGE/share/licenses/LICENSE"

TARBALL="whatson-server-$VERSION-linux-x86_64.tar.gz"
tar czf "$OUT/$TARBALL" -C "$STAGE" whatson web share
echo "    built $TARBALL"

# One checksum file per artifact, in sha256sum's own format.
(
    cd "$OUT"
    for f in *; do
        case "$f" in *.sha256) continue ;; esac
        [ -f "$f" ] || continue
        sha256sum "$f" > "$f.sha256"
    done
)
