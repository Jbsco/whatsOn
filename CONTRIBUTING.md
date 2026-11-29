# Contributing

## Building and testing

The gate is one script, identical locally and in CI:

```sh
bash ci/check.sh
```

It runs formatting, clippy with warnings denied, the test suite, a
type-check of the server and the desktop client for both Apple targets, and
the WASM build. Green locally means green in CI by construction; run it
before pushing. The toolchain is pinned by `rust-toolchain.toml` (rustup resolves
it automatically), and `dx` (the Dioxus CLI) is needed for the WASM gate.

Player code paths have their own builds beyond the default gate:

```sh
# Linux embedded player (needs system libmpv)
cargo clippy --bin whatson-desktop --features desktop,native-embed -- -D warnings

# Windows client, cross-compiled (needs cargo-xwin)
cargo xwin clippy --release --bin whatson-desktop \
    --features desktop,native-player --target x86_64-pc-windows-msvc -- -D warnings
```

Changes touching `src/player/` or the shell player should pass all three.

## History model

`main`'s first-parent lineage is a ladder: one merge commit per PR, with
every PR's commits stemming from the previous merge commit, so
`git log --graph` renders each PR as its own rung. This keeps bisects
clean, makes a PR an atomic revert unit, and preserves the PR linkage in
the merge commit.

What that means in practice:

- Branch from current `origin/main`; rebase onto it again before merging
  (the ruleset's strict up-to-date rule enforces this).
- PRs merge as merge commits only. Never squash or rebase through the
  GitHub API: both rewrite the commits and strip their signatures.
- Wait for the PR's checks to pass on the final SHA before merging; a
  required check is bound to the exact commit.
- For stacked PRs: merge the bottom PR, retarget the next PR to `main`
  before deleting the merged branch, rebase it onto the new `main`,
  force-push with lease, re-save the PR body (auto-close references only
  parse against the default branch), and repeat.

Commits are GPG-signed; the ruleset requires verified signatures on
`main` and blocks force pushes. Review requests route to the maintainer
through `.github/CODEOWNERS`, and a pull request from anyone else needs the
maintainer's approval before it can merge; a push after that approval asks
for it again. Every merge to `main` automatically tags
the next patch version and publishes a rolling release.

## Commit and PR register

- Subjects: `area: change` in the imperative, concrete, with the key
  mechanism or measurement inline. Bodies: mechanism, change, rationale,
  tests, in plain prose.
- State what is known and how it was verified; carry uncertainty honestly.
  Claims of resolution follow verification, stated plainly.
- PR bodies open with their `Fixes #N` lines, reference related issues
  inline, and list residuals filed rather than carried.
- No em dashes; use commas, colons, parentheses, or hyphens.
- Repository content is written timeless: no references to the authoring
  session or dated decision markers. Status lives in the tracker.

## Content rules

- No real media titles, library paths, or personal data in tracked files
  or on the tracker. Examples use placeholder names (`some-show`,
  `Show Sequel`); test fixtures use fictional shows that preserve the
  mechanic under test.
- Licensing: the project is AGPL-3.0-or-later; third-party components
  keep their own licenses with texts vendored beside them (see the
  README's third-party table). New vendored content follows the same
  pattern: attribution README, license text alongside, and inclusion in
  the artifact notices written by `packaging/build-clients.sh`.
- Contributions: unless you state otherwise, any contribution you submit
  for inclusion in whatsOn is licensed under the MIT License, with no
  further terms. The project as a whole is distributed under
  AGPL-3.0-or-later. MIT on incoming changes allows a later licence
  change without asking each contributor again.

## Issues

`docs/TROUBLESHOOTING.md` separates media-file defects from pipeline bugs;
playback reports should carry its discriminators (codec layout, one client
or both, magnitude and shape, whether a reload clears it). Residual or
newly-discovered minor issues get their own tracked issue rather than
riding an unrelated PR.
