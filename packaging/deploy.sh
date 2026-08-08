#!/usr/bin/env bash
#
# whatsOn — build and deploy a release to the server.
#
# Runs on the BUILD machine (needs Rust + the `dx` CLI). Builds an optimized
# binary + WASM frontend, pushes them to a versioned release directory on the
# server, atomically flips the `current` symlink, and restarts the service.
#
# CONFIG-SAFE: only ever writes under /opt/whatson/releases/<version>. The
# config (/etc/whatson) and database (/var/lib/whatson) are never touched, so
# upgrades cannot lose configured channels.
#
# The restart is gated on active viewers: if any stream is playing, the
# deploy aborts before touching the service. Pass --force to restart anyway.
#
# Env overrides:
#   WHATSON_HOST   ssh target for the server (default: nodelab-srv)
#   WHATSON_BASE   remote install base (default: /opt/whatson)
#   KEEP_RELEASES  how many old releases to retain (default: 5)
set -euo pipefail

HOST="${WHATSON_HOST:-nodelab-srv}"
BASE="${WHATSON_BASE:-/opt/whatson}"
KEEP="${KEEP_RELEASES:-5}"
FORCE=0
[ "${1:-}" = "--force" ] && FORCE=1
REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_DIR"

# Resolve the dx CLI (often in ~/.cargo/bin, which non-login shells may miss)
DX="$(command -v dx || true)"
[ -n "$DX" ] || DX="$HOME/.cargo/bin/dx"
[ -x "$DX" ] || { echo "ERROR: dx CLI not found (cargo install dioxus-cli)"; exit 1; }

VERSION="$(git describe --tags --always --dirty 2>/dev/null || git rev-parse --short HEAD)"
REL="$BASE/releases/$VERSION"

echo "==> Deploying whatsOn $VERSION to $HOST:$REL"

# 1. Build (optimized) on this machine
echo "--> cargo build --release"
cargo build --release --bin whatson
echo "--> dx build --release --platform web (clean dist)"
# dx accumulates old hashed assets in the output dir across builds — a stale
# index.html (or a cached one server-side) can then still resolve against
# obsolete wasm. Ship exactly one generation.
rm -rf target/dx/whatson-web/release/web/public
dx build --release --platform web --bin whatson-web

WASM_DIST="target/dx/whatson-web/release/web/public"
[ -f "$WASM_DIST/index.html" ] || { echo "ERROR: WASM dist not found at $WASM_DIST"; exit 1; }

# 1b. Native desktop client artifact (served by the web GUI, #134).
# Skipped with SKIP_NATIVE_CLIENT=1 or when system libmpv is absent.
if [ "${SKIP_NATIVE_CLIENT:-0}" != "1" ] && pkg-config --exists mpv 2>/dev/null; then
    echo "--> cargo build --release (native client)"
    cargo build --release --bin whatson-desktop --features desktop,native-embed
    NC_NAME="whatson-desktop-$VERSION-linux-x86_64.tar.gz"
    NC_STAGE="$(mktemp -d)"
    install -m 0755 target/release/whatson-desktop "$NC_STAGE/whatson-desktop"
    cat > "$NC_STAGE/README.txt" <<TXT
whatsOn native desktop client ($VERSION, linux x86_64)

Requires: mpv/libmpv (pacman -S mpv | apt install mpv libmpv2).
Run:      ./whatson-desktop --server-url http://<your-whatson-server>:3000
Update:   re-download from the server's home page after a server upgrade.
TXT
    # Fresh stage: this dir persists across deploys (it lives outside the
    # cleaned wasm dist), and stale artifacts otherwise ride along forever.
    rm -rf "$WASM_DIST/../clients-stage"
    mkdir -p "$WASM_DIST/../clients-stage"
    tar czf "$WASM_DIST/../clients-stage/$NC_NAME" -C "$NC_STAGE" whatson-desktop README.txt
    rm -rf "$NC_STAGE"
    echo "    staged $NC_NAME"
else
    echo "--> native client artifact skipped"
fi

# 1c. Windows client artifact, cross-compiled via cargo-xwin (clang + the
# MSVC-ABI target; the WebView2 stack links only against the real SDK).
# Skipped with SKIP_NATIVE_CLIENT=1 or when cargo-xwin is absent.
if [ "${SKIP_NATIVE_CLIENT:-0}" != "1" ] && command -v cargo-xwin >/dev/null 2>&1; then
    echo "--> cargo xwin build --release (windows client)"
    cargo xwin build --release --bin whatson-desktop --features desktop \
        --target x86_64-pc-windows-msvc
    WC_NAME="whatson-desktop-$VERSION-windows-x86_64.zip"
    WC_STAGE="$(mktemp -d)"
    cp target/x86_64-pc-windows-msvc/release/whatson-desktop.exe "$WC_STAGE/"
    cat > "$WC_STAGE/README.txt" <<TXT
whatsOn native client ($VERSION, windows x86_64)

Requires: WebView2 runtime (present on current Windows 10/11 via Edge).
Run:      whatson-desktop.exe --server-url http://<your-whatson-server>:3000
Update:   re-run the install line from the server's home page.
TXT
    mkdir -p "$WASM_DIST/../clients-stage"
    (cd "$WC_STAGE" && python3 -m zipfile -c "$OLDPWD/$WASM_DIST/../clients-stage/$WC_NAME" whatson-desktop.exe README.txt)
    rm -rf "$WC_STAGE"
    echo "    staged $WC_NAME"
else
    echo "--> windows client artifact skipped"
fi

# 2. Stage the release payload (binary + web/)
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
install -m 0755 target/release/whatson "$STAGE/whatson"
mkdir -p "$STAGE/web"
cp -r "$WASM_DIST/." "$STAGE/web/"
# Client artifacts ride the release; the server serves them at /clients/.
if [ -d "$WASM_DIST/../clients-stage" ]; then
    mkdir -p "$STAGE/clients"
    cp "$WASM_DIST/../clients-stage/"* "$STAGE/clients/" 2>/dev/null || true
fi

# 3. Push to a fresh versioned release dir (owned by the deploy user, no root)
ssh "$HOST" "mkdir -p '$REL'"
rsync -a --delete "$STAGE/" "$HOST:$REL/"
# rsync -a propagates the staging dir's perms; `mktemp -d` makes it 0700, which
# would leave the release dir untraversable by the unprivileged service user
# (ExecStart → 203/EXEC "Permission denied"). Make it world-readable/traversable.
ssh "$HOST" "chmod -R a+rX '$REL'"

# 4. Preflight: refuse to upgrade while clients are streaming (unless --force).
# Queries the running service's /health over server-side loopback, so it works
# regardless of how the web port is firewalled externally. Done BEFORE the
# symlink flip so an abort leaves the running release fully consistent — the
# staged payload just sits unreferenced until the next deploy reuses/prunes it.
echo "--> checking for active viewers"
ACTIVE="$(ssh "$HOST" "curl -fs --max-time 3 http://127.0.0.1:${WHATSON_PORT:-3000}/health 2>/dev/null | sed -n 's/.*\"active_streams\":\([0-9]*\).*/\1/p'" || true)"
if [ -z "$ACTIVE" ]; then
    echo "    (could not read /health — service may be down or pre-upgrade; proceeding)"
elif [ "$ACTIVE" -gt 0 ] 2>/dev/null; then
    if [ "$FORCE" -eq 1 ]; then
        echo "    $ACTIVE active stream(s) — --force given, upgrading anyway"
    else
        echo "ERROR: $ACTIVE client stream(s) in flight. Aborting to avoid interrupting playback."
        echo "       Nothing was changed on $HOST (release $VERSION is staged but not activated)."
        echo "       Re-run with --force to upgrade anyway, or wait for viewers to finish."
        exit 3
    fi
else
    echo "    no active viewers"
fi

# 5. Atomic symlink flip
ssh "$HOST" "ln -sfn '$REL' '$BASE/current.new' && mv -Tf '$BASE/current.new' '$BASE/current'"

# 6. Restart. The service restarts itself via its viewer-guarded apply
# endpoint (clean exit + systemd Restart=always brings up the NEW binary) —
# no privileges needed. Falls back to privileged restart when the service
# isn't running (first install) or the endpoint predates this mechanism.
echo "--> restarting whatson (self-apply)"
APPLY="$(ssh "$HOST" "curl -fs --max-time 5 -X POST 'http://127.0.0.1:${WHATSON_PORT:-3000}/api/config/apply?force=true'" || true)"
case "$APPLY" in
    *'"restarting":true'*) echo "    service restarting itself" ;;
    *)
        echo "    self-apply unavailable — falling back to privileged restart"
        ssh -t "$HOST" "sudo systemctl restart whatson"
        ;;
esac

# 6. Verify + prune old releases
sleep 2
ssh "$HOST" "bash -s" <<EOF
set -e
echo "current -> \$(readlink '$BASE/current')"
echo "status  -> \$(systemctl is-active whatson)"
# keep the newest \$KEEP releases (plus whatever current points at)
CUR="\$(readlink -f '$BASE/current')"
ls -1dt '$BASE'/releases/*/ 2>/dev/null | tail -n +\$(( $KEEP + 1 )) | while read -r old; do
    [ "\$(readlink -f "\$old")" = "\$CUR" ] && continue
    rm -rf "\$old" && echo "pruned \$old"
done
EOF

echo "==> Deployed $VERSION"
