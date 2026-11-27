#!/usr/bin/env bash
#
# whatsOn — did anything the AUR package installs change between two refs?
#
#   packaging/aur-changed.sh <from> <to>
#
# Exits 0 and lists the changed paths when it did, exits 1 when it did not.
# The AUR workflow uses it to skip a release that differs from the packaged
# one only in documents, CI or tooling.
set -euo pipefail

from="${1:?usage: aur-changed.sh <from> <to>}"
to="${2:?usage: aur-changed.sh <from> <to>}"
cd "$(dirname "${BASH_SOURCE[0]}")/.."

# Sources of the server, frontend and clients; what a release ships beside
# them; and the package's own files.
paths=(
    src assets migrations
    Cargo.toml Cargo.lock build.rs Dioxus.toml rust-toolchain.toml
    config/channels.yaml LICENSE
    packaging/whatson.service packaging/whatson-index.service packaging/whatson-index.timer
    packaging/server-payload.sh packaging/build-clients.sh
    packaging/aur
)
changed="$(git diff --name-only "$from" "$to" -- "${paths[@]}")"
[ -n "$changed" ] || exit 1
printf '%s\n' "$changed"
