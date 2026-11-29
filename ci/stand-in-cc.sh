#!/usr/bin/env bash
# Stand-in C compiler for `cargo check` on a target that this machine has no
# C toolchain for (the Apple targets, on Linux). It answers the cc crate's
# probes as clang and writes an empty file for every output, so build
# scripts finish and rustc type-checks the Rust code. Nothing it writes can
# be linked: never point `cargo build` at it.
out=""
prev=""
for arg in "$@"; do
    case "$arg" in
        -E) echo "clang"; exit 0 ;;
        "-?") exit 1 ;;
        --version | -v) echo "clang version 17.0.0 (stand-in)"; exit 0 ;;
    esac
    [ "$prev" = "-o" ] && out="$arg"
    prev="$arg"
done
[ -n "$out" ] && : > "$out"
exit 0
