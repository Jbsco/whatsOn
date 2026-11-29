#!/usr/bin/env bash
# ci/check.sh — the PR gate, identical locally and in CI (#49).
#
# Green here ⇒ green in CI, definitionally: the GitHub Actions workflow runs
# THIS script and encodes no gate logic of its own. Run it from anywhere in
# the repo before pushing.
#
# Gates run fail-fast in cheapness order. Every gate is judged by EXIT CODE
# only — never by grepping output for error patterns (rsx macro errors print
# `error:` without `error[`, which pattern-greps miss).
set -euo pipefail
cd "$(dirname "$0")/.."

step() { printf '\n== %s\n' "$*"; }

step "cargo fmt --check"
cargo fmt --all -- --check

step "cargo clippy (-D warnings)"
cargo clippy --all-targets -- -D warnings

step "cargo test"
cargo test

# macOS gate (#310). Nobody on the project has a Mac, so this type-check is
# what keeps `cfg(target_os = "macos")` code compiling between reports. Build
# scripts that compile C get a stand-in compiler: Linux has none for Apple
# targets, and a type-check links nothing.
if [ "$(uname -s)" != Darwin ]; then
    export CC_aarch64_apple_darwin="$PWD/ci/stand-in-cc.sh"
    export CC_x86_64_apple_darwin="$PWD/ci/stand-in-cc.sh"
fi
APPLE=(--target aarch64-apple-darwin --target x86_64-apple-darwin)

step "cargo check (Apple targets, server)"
cargo check "${APPLE[@]}" --bin whatson

step "cargo check (Apple targets, desktop client)"
cargo check "${APPLE[@]}" --bin whatson-desktop --features desktop,native-player

# Wasm gate. MUST pin --bin whatson-web: the default `whatson` bin imports
# server-only modules and can never compile for wasm32, so a bare
# `dx build --platform web` fails even on a healthy tree.
#
# Known-benign: wasm-opt may SIGABRT on this codebase ("compile unit size
# was incorrect" — DWARF); dx then ships the unoptimized wasm-bindgen output
# and still exits 0. That fallback is tolerated deliberately — this gate
# asserts "the frontend compiles for wasm32", not "wasm-opt succeeded".
# Larger bundle, no -O pass; revisit if a binaryen/dx pair fixes it.
if command -v dx >/dev/null 2>&1; then
    step "dx build (wasm, --bin whatson-web)"
    dx build --release --platform web --bin whatson-web
else
    # dx-less environments (bare toolchains): the compile-only proxy the
    # issue blesses. CI installs dx, so CI always takes the dx path above.
    step "cargo check wasm proxy (dx not installed)"
    cargo check --release --target wasm32-unknown-unknown --bin whatson-web
fi

printf '\n== all gates green\n'
