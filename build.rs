//! Bake the build identity into the binary (and wasm bundle) at compile time.
//!
//! `git describe --tags --always --dirty` is the SAME string deploy.sh uses
//! to name `/opt/whatson/releases/<name>`, so the page footer, /health, and
//! the release directory all agree about which build is running — the page a
//! tester is looking at answers "which PR build is this?" by itself.

use std::process::Command;

fn main() {
    let describe = Command::new("git")
        .args([
            "describe",
            "--tags",
            "--match",
            "v*",
            "--abbrev=8",
            "--always",
            "--dirty",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=WHATSON_GIT_VERSION={describe}");

    // Re-run when HEAD moves (or refs update) so the baked string tracks
    // commits instead of going stale in the incremental cache.
    println!("cargo:rerun-if-changed=.git/HEAD");
    println!("cargo:rerun-if-changed=.git/refs");
    println!("cargo:rerun-if-changed=.git/packed-refs");
}
