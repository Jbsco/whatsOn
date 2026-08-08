#!/usr/bin/env bash
#
# whatsOn — build the native desktop client artifacts.
#
# The single source of truth for client-artifact building and naming, shared
# by deploy.sh and CI (#149). Each platform auto-skips when its toolchain is
# absent, so the same script runs on a workstation and a runner.
#
#   usage: build-clients.sh <version> <output-dir>
#
# Produces (toolchain permitting):
#   whatson-desktop-<version>-linux-x86_64.tar.gz    (needs system libmpv)
#   whatson-desktop-<version>-windows-x86_64.zip     (needs cargo-xwin)
set -euo pipefail

VERSION="${1:?version}"
OUT="${2:?output dir}"
REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_DIR"
# Absolutize: the zip step runs inside a cd-subshell, where a relative
# output path would resolve wrongly.
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"

# Linux client (embedded native player; links system libmpv)
if pkg-config --exists mpv 2>/dev/null; then
    echo "--> cargo build --release (linux client)"
    cargo build --release --bin whatson-desktop --features desktop,native-embed
    NC_NAME="whatson-desktop-$VERSION-linux-x86_64.tar.gz"
    NC_STAGE="$(mktemp -d)"
    install -m 0755 target/release/whatson-desktop "$NC_STAGE/whatson-desktop"
    install -m 0644 assets/icon/whatson-256.png "$NC_STAGE/whatson.png"
    cat > "$NC_STAGE/README.txt" <<TXT
whatsOn native desktop client ($VERSION, linux x86_64)

Requires: mpv/libmpv (pacman -S mpv | apt install mpv libmpv2).
Run:      ./whatson-desktop --server-url http://<your-whatson-server>:3000
Update:   re-run the install line from the server's home page.
TXT
    tar czf "$OUT/$NC_NAME" -C "$NC_STAGE" whatson-desktop whatson.png README.txt
    rm -rf "$NC_STAGE"
    echo "    built $NC_NAME"
else
    echo "--> linux client skipped (no system libmpv)"
fi

# Windows client (WebView2 video path), cross-compiled via cargo-xwin
if command -v cargo-xwin >/dev/null 2>&1; then
    echo "--> cargo xwin build --release (windows client)"
    cargo xwin build --release --bin whatson-desktop --features desktop \
        --target x86_64-pc-windows-msvc
    WC_NAME="whatson-desktop-$VERSION-windows-x86_64.zip"
    WC_STAGE="$(mktemp -d)"
    cp target/x86_64-pc-windows-msvc/release/whatson-desktop.exe "$WC_STAGE/"
    cp assets/icon/whatson.ico "$WC_STAGE/"
    cat > "$WC_STAGE/README.txt" <<TXT
whatsOn native client ($VERSION, windows x86_64)

Requires: WebView2 runtime (present on current Windows 10/11 via Edge).
Run:      whatson-desktop.exe --server-url http://<your-whatson-server>:3000
Update:   re-run the install line from the server's home page.
TXT
    (cd "$WC_STAGE" && python3 -m zipfile -c "$OUT/$WC_NAME" whatson-desktop.exe whatson.ico README.txt)
    rm -rf "$WC_STAGE"
    echo "    built $WC_NAME"
else
    echo "--> windows client skipped (no cargo-xwin)"
fi
