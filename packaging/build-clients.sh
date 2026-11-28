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

# Bundled mpv for the Windows client (#148): a pinned upstream build, cached
# by content hash. It comes from mpv's SourceForge archive, which keeps old
# builds; GitHub releases of mpv-winbuild-cmake are pruned. Override
# MPV_WIN_URL/MPV_WIN_SHA256 to bump the pin; set SKIP_MPV_BUNDLE=1 to build
# without it (the client then needs mpv on PATH).
MPV_WIN_URL="${MPV_WIN_URL:-https://downloads.sourceforge.net/project/mpv-player-windows/64bit/mpv-x86_64-20260809-git-dd5d17d328.7z}"
MPV_WIN_SHA256="${MPV_WIN_SHA256:-fa0dd286b24e9c927203b2a5eaa2e1948891d69eb22e9826120d4ce7fc2bc4c4}"

# Third-party license notices shipped with every artifact: both binaries
# embed mpv's on-screen-controller script (GPL-2.0-or-later) and ship the
# Noto emoji icon (Apache-2.0), and the Windows zip also bundles an upstream
# GPL mpv build whose archive carries no license text of its own.
write_third_party() {
    {
        cat <<'HDR'
Third-party components
======================

mpv on-screen controller (osc.lua)
    Embedded in whatson-desktop; from the mpv project (GPL-2.0-or-later).
    Source: https://github.com/mpv-player/mpv (player/lua/osc.lua)
    Local modifications are marked in the file; see assets/osc/ in the
    whatsOn repository.

Bundled mpv build (Windows artifact only; mpv\mpv.exe, GPL)
    Build:  https://github.com/shinchiro/mpv-winbuild-cmake
    Source: https://github.com/mpv-player/mpv

Application icon (whatson.png / whatson.ico)
    Television emoji from Noto Emoji (Apache License 2.0).
    Source: https://github.com/googlefonts/noto-emoji

The GNU GPL v2 text follows; the Apache License 2.0 text follows it.

HDR
        cat assets/osc/LICENSE
        printf '\n\n'
        cat assets/icon/LICENSE
    } > "$1"
}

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
License:  whatsOn is AGPL-3.0-or-later (LICENSE.txt); embedded third-party
          components are listed in THIRD-PARTY-LICENSES.txt.
Source:   https://github.com/Jbsco/whatsOn (tag $VERSION)
TXT
    install -m 0644 LICENSE "$NC_STAGE/LICENSE.txt"
    write_third_party "$NC_STAGE/THIRD-PARTY-LICENSES.txt"
    tar czf "$OUT/$NC_NAME" -C "$NC_STAGE" whatson-desktop whatson.png README.txt LICENSE.txt THIRD-PARTY-LICENSES.txt
    rm -rf "$NC_STAGE"
    echo "    built $NC_NAME"
else
    echo "--> linux client skipped (no system libmpv)"
fi

# Windows client (WebView2 video path), cross-compiled via cargo-xwin
if command -v cargo-xwin >/dev/null 2>&1; then
    echo "--> cargo xwin build --release (windows client)"
    cargo xwin build --release --bin whatson-desktop --features desktop,native-player \
        --target x86_64-pc-windows-msvc
    WC_NAME="whatson-desktop-$VERSION-windows-x86_64.zip"
    WC_STAGE="$(mktemp -d)"
    cp target/x86_64-pc-windows-msvc/release/whatson-desktop.exe "$WC_STAGE/"
    cp assets/icon/whatson.ico "$WC_STAGE/"
    cat > "$WC_STAGE/README.txt" <<TXT
whatsOn native client ($VERSION, windows x86_64)

Requires: WebView2 runtime (present on current Windows 10/11 via Edge).
Bundled:  mpv (the embedded video player, GPL) under mpv\\.
Run:      whatson-desktop.exe --server-url http://<your-whatson-server>:3000
Update:   re-run the install line from the server's home page.
License:  whatsOn is AGPL-3.0-or-later (LICENSE.txt); the bundled mpv and
          other third-party components are listed in THIRD-PARTY-LICENSES.txt.
Source:   https://github.com/Jbsco/whatsOn (tag $VERSION)
TXT
    install -m 0644 LICENSE "$WC_STAGE/LICENSE.txt"
    write_third_party "$WC_STAGE/THIRD-PARTY-LICENSES.txt"
    MPV_PARTS=""
    if [ "${SKIP_MPV_BUNDLE:-0}" != "1" ] && command -v 7z >/dev/null 2>&1; then
        MPV_CACHE="${MPV_WIN_CACHE:-$HOME/.cache/whatson-mpv-win}"
        mkdir -p "$MPV_CACHE"
        MPV_7Z="$MPV_CACHE/$(basename "$MPV_WIN_URL")"
        if ! echo "$MPV_WIN_SHA256  $MPV_7Z" | sha256sum -c --quiet - 2>/dev/null; then
            echo "    fetching bundled mpv ($(basename "$MPV_WIN_URL"))"
            curl -fL --retry 3 -o "$MPV_7Z" "$MPV_WIN_URL"
        fi
        echo "$MPV_WIN_SHA256  $MPV_7Z" | sha256sum -c --quiet -
        mkdir -p "$WC_STAGE/mpv"
        7z e -y -o"$WC_STAGE/mpv" "$MPV_7Z" mpv.exe d3dcompiler_43.dll >/dev/null
        MPV_PARTS="mpv"
    else
        echo "    WARNING: mpv bundle skipped (SKIP_MPV_BUNDLE or no 7z): the client will need mpv on PATH"
    fi
    (cd "$WC_STAGE" && python3 -m zipfile -c "$OUT/$WC_NAME" whatson-desktop.exe whatson.ico README.txt LICENSE.txt THIRD-PARTY-LICENSES.txt $MPV_PARTS)
    rm -rf "$WC_STAGE"
    echo "    built $WC_NAME"
else
    echo "--> windows client skipped (no cargo-xwin)"
fi
