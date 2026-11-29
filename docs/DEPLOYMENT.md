# Deployment

whatsOn deploys as a single binary that serves its web frontend and streams
media over HTTP on the local network. This describes the **release-directory**
deploy model used for a self-hosted server, and the Arch Linux package built
from its releases.

## Design goals

- **Config safety is absolute.** Configuration (`/etc/whatson/`) and the
  database (`/var/lib/whatson/`) live *outside* the release tree. Deploys and
  rollbacks only ever write under `/opt/whatson/releases/<version>/`, so a
  user's configured channels can never be lost to an upgrade.
- **Repeatable, atomic upgrades.** Each deploy is a fresh versioned directory;
  going live is a single atomic symlink flip. Rollback is the same flip in
  reverse.
- **Build where it's fast, run where it's steady.** The optimized build
  (Rust + `dx`) happens on a build machine; the server needs no toolchain -
  only the binary and the WASM dist are shipped.

## Layout

```
/opt/whatson/
  releases/
    <version>/            # git describe or short SHA
      whatson             # release binary
      web/                # WASM frontend (index.html, assets/, wasm/)
  current -> releases/<version>   # atomic symlink; what the service runs

/etc/whatson/channels.yaml        # config, never touched by deploy/rollback
/var/lib/whatson/whatson.db       # database, never touched by deploy/rollback
/etc/systemd/system/whatson.service
```

The binary locates its frontend via `--web-root /opt/whatson/current/web`
(absolute, symlink-resolved at request time), so a symlink flip swaps both the
binary and its assets together.

## First-time setup (on the server, once)

```bash
# from a checkout of the repo on the server (or copy packaging/ over)
sudo packaging/install.sh
```

This creates the `whatson` service user (in the `render` group for VAAPI), the
directories, installs the systemd unit, and **seeds `/etc/whatson/channels.yaml`
only if it does not already exist**. The seeded config keeps its database at
`/var/lib/whatson/whatson.db`. It grants the deploy user ownership of
`/opt/whatson` so subsequent pushes need no root. Override the accounts with
`WHATSON_USER=` and `DEPLOY_USER=`.

The shipped units wait for `/media`, where the example config keeps its
library. A host whose library is mounted elsewhere names its mount points in
a drop-in for each service, which no later install or deploy overwrites:

```bash
sudo systemctl edit whatson whatson-index
# [Unit]
# RequiresMountsFor=/mnt/library-a /mnt/library-b
```

The script is safe to run again after a version bump. A re-run keeps what the
host set for itself:

- `/etc/whatson/channels.yaml` is never overwritten.
- Service account and owner of `/opt/whatson` stay as installed.
- Unit files that change are first saved under `/etc/whatson/unit-backups/`.
  Mount points an old unit waited for move into a drop-in
  (`<unit>.d/10-local-mounts.conf`), written once and never rewritten.
- Unit files with other settings of their own are left as is and reported.
  `WHATSON_REPLACE_UNITS=1` replaces one after saving it.

## Deploy / upgrade (from the build machine)

Merged changes reach the server by running the deploy script from a machine with
the Rust toolchain and the `dx` CLI:

```bash
packaging/deploy.sh            # build → push → flip → restart → prune
packaging/deploy.sh --force    # ... overriding the viewer guard (step 3)
```

`WHATSON_HOST` selects the ssh target (default `whatson-server`); `WHATSON_BASE`
and `KEEP_RELEASES` (default 5) override the install base and retention. A
build machine keeps its own target in `~/.config/whatson/deploy.env`, one
`KEY=VALUE` per line, so no checkout has to name it; the environment wins over
that file. The script first checks that it can reach the server. Then it:

1. Builds the optimized binary and the WASM frontend locally, shipping exactly
   one asset generation (the dist is cleaned first, so a stale `index.html` can
   never resolve against obsolete WASM).
2. Pushes them to a fresh `releases/<version>` directory over SSH, no root.
3. **Viewer guard.** It reads the running service's `/health` over the server's
   loopback and, if any client stream is in flight, **aborts before the symlink
   flip**, the staged release simply sits unreferenced, and the running release
   is untouched. So an upgrade never interrupts playback. `--force` overrides.
4. Flips the `current` symlink atomically.
5. **Restarts without root.** It POSTs `/api/config/apply?force=true`; the
   service exits cleanly and systemd (`Restart=always`) brings the new binary
   up. It falls back to `sudo systemctl restart whatson` only when that endpoint
   is unavailable (first install, or a release predating the mechanism).
6. Prunes old releases to the newest `KEEP_RELEASES`, never the live one.

First deploy only, then enable at boot:

```bash
sudo systemctl enable --now whatson
```

## Rollback

```bash
packaging/rollback.sh --list       # show releases + which is current
packaging/rollback.sh              # flip to the previous release
packaging/rollback.sh <version>    # flip to a specific release
```

## Validate config before/after

```bash
/opt/whatson/current/whatson --config /etc/whatson/channels.yaml --check-config
```

## Server prerequisites

- `ffmpeg`/`ffprobe` in PATH (streaming + transcode).
- For hardware transcoding: a VAAPI render node (`/dev/dri/renderD128`); the
  service user must be in the `render` group (install.sh handles this). Without
  it, transcoding falls back to CPU (libx264) automatically.
- Media readable by the service user. `ProtectHome=read-only` in the unit
  allows reading media under `/home`; media under `/mnt` is read-only-accessible
  under `ProtectSystem=strict`. If media lives elsewhere, adjust the unit.
- Firewall the web port to the trusted LAN; do not port-forward the UI. This is
  a LAN broadcast service, not an internet-facing one.

## Automatic media indexing

Media is indexed by a separate oneshot unit on a timer, independent of the web
service:

```bash
sudo systemctl enable --now whatson-index.timer
```

- The timer runs `whatson-index.service` daily (04:30) and ~2 min after boot;
  `Persistent=true` catches runs missed while powered off.
- The indexer is **incremental**: only files not already in the database are
  probed with `ffprobe`, and rows for files that have vanished are pruned, a
  routine run reads directory listings only. The first run over a large library
  probes everything (~25 files/s observed; the unit allows up to 4 h for it);
  later runs finish in seconds.
- Rows under a source path that could not be read, or under an empty source
  root, are kept and named in a warning. An unmounted volume therefore leaves
  the index intact. To drop such rows on purpose, remove that source from the
  config and index again.
- On completion it POSTs `/api/schedule/refresh`, so a running server drops its
  schedule cache and re-reads the database **live, no restart, viewers
  uninterrupted**. New media shows up in the guide within a day, or immediately
  if the service is triggered by hand (`systemctl start whatson-index.service`).
- To force a full re-probe (e.g. files replaced in place):
  ```bash
  sudo -u whatson /opt/whatson/current/whatson \
      --config /etc/whatson/channels.yaml --index-only --index-full --web-port 0
  ```

## Interacting with a running server

- **Health / which release is live:**
  ```bash
  curl -fs http://<host>:3000/health
  # {"status":"ok","active_streams":N,"channels":N,"version":"<git-describe>"}
  ```
  `version` identifies the running release; `active_streams` is what the deploy
  viewer guard reads.
- **Logs:** `journalctl -u whatson -f` (and `-u whatson-index` for indexing).
- **What's deployed:** `readlink /opt/whatson/current`, cross-checked against the
  `/health` `version`.
- **Config changes:** edit `/etc/whatson/channels.yaml` and validate with
  `--check-config`, or use the in-GUI channel builder (Config tab). Its Apply
  button checks the config, writes it (backed up and atomically replaced) and
  triggers the same viewer-guarded self-restart to load it. With viewers
  watching, the change is saved and waits: the page shows "Saved, waiting for
  a restart" until Apply is pressed again. Config and the database live
  outside the release tree, so deploys and rollbacks never touch them.

## Native client distribution

The server distributes the native desktop client the way it serves the web
client. Artifacts staged under `clients/` in the release directory
(`whatson-desktop-<version>-<os>-<arch>.tar.gz|.zip`) are listed at
`/api/clients` and distributed through the install one-liners on the web
GUI's home page;
`packaging/build-clients.sh` is the single source for building both client
artifacts (Linux needs system libmpv; Windows cross-builds via `cargo-xwin`;
each auto-skips without its toolchain). `deploy.sh` calls it
(`SKIP_NATIVE_CLIENT=1` skips), CI runs it as a required PR check, and every
merge to main publishes a rolling GitHub release (tagged `vX.Y.Z`) carrying
both client artifacts plus the server payload. Versions are per-merge
patch tags: the release action tags each merge to main as the next
`vX.Y.Z` on the current major.minor line before building, so releases,
artifact names, and `/health` are the same clean tag. Milestone bumps are
manual, pushing an annotated `vX.(Y+1).0` resets the patch line. Between
merges, working builds describe as `vX.Y.Z-<n>-g<sha>`. Artifacts built elsewhere can also be dropped into the same
directory, they are served only if their version matches the server. Re-downloading after a server upgrade is the
client update pathway, the server only ever offers client builds whose
version matches its own (mismatched files are ignored and swept at startup),
so a drop-in artifact must be built from the same commit as the deployed
server and named with that version. `WHATSON_CLIENTS_DIR` overrides the directory. The Linux client
requires mpv/libmpv at runtime; the Windows zip bundles its own mpv (a
pinned upstream build fetched by build-clients.sh) for the embedded
player. Both run with
`whatson-desktop --server-url http://<server>:3000`.

The Linux archive bundles the `libxdo` that its build links, under `lib/`.
Its install script puts that library in `~/.local/lib/whatson-desktop`, where
the client's run path finds it.

Installed native clients update themselves: while the server offers a build
whose version differs from the running one, the client shows an update button
(and an asterisk on the brand from any screen) that runs the pair's install
script, verifies the new binary executes, counts down, and relaunches into
the new build. The relaunch strips launch-scoped environment variables
(GDK_BACKEND and the single-use activation tokens) so the new instance
selects its display backend exactly as a fresh session launch would. On
Windows the installer renames the running exe aside before extracting (a
locked image cannot be deleted); the relaunched client sweeps the leftover
at startup. The web client surfaces the same availability as a hard-refresh
notice, with a cyan asterisk in place of the pink one.

A browser tab that was open before a deploy runs the previous bundle until
it is refreshed. Such a tab plays nothing: its player shows a refresh
notice, and the server answers 409 to stream requests tagged with another
build. An always-on browser display therefore needs one refresh after each
deploy. Players that send no build tag (the native clients, command-line
tools) are unaffected.

## Host-specific operator notes

This document is intentionally generic. Specifics for a given deployment, the
exact host, media mounts, channel lineup, and change history, belong in a local
operator note kept with the checkout rather than in the repository, so this file
stays portable.

## Arch Linux package

`packaging/aur/` is an AUR package, `whatson-bin`, built from release assets
alone. One package sets up a whole deployment:

- server and frontend under `/usr/lib/whatson/`, with both client artifacts
  in `clients/` beside the web root, so the server offers them as a deployed
  release does
- `whatson.service`, `whatson-index.service` and `whatson-index.timer`, with
  their paths set for that layout
- service account `whatson`, created through sysusers
- example config, copied to `/etc/whatson/channels.yaml` only when none
  exists, with its database at `/var/lib/whatson/whatson.db`

After installing, edit the config and start the units:

```bash
whatson --config /etc/whatson/channels.yaml --check-config
systemctl enable --now whatson.service whatson-index.timer
```

An upgrade replaces files under `/usr/lib/whatson/` and touches neither
`/etc/whatson` nor `/var/lib/whatson`. The running service keeps its old build
until it restarts, so restart it when no one is watching. Mount points other
than `/media` go in a drop-in, as described under first-time setup.

Releases supply what the package needs. `packaging/server-payload.sh` puts the
unit files, the example config and the licence text in the server tarball, and
writes a `.sha256` file beside every artifact.

`.github/workflows/aur.yml` keeps the package at the latest release. Nightly
and on demand, it compares the latest release with the AUR package's version
and runs `packaging/aur.sh`, which sets `pkgver` and the checksums, writes
`.SRCINFO`, builds the package as a check, commits and pushes. It skips a
release that changed nothing the package installs since the packaged version
(`packaging/aur-changed.sh` lists what counts), so a documents-only merge
publishes no update. Two settings turn it on:

- repository variable `AUR_PACKAGE`: the package's name
- environment `aur` with secret `AUR_SSH_PRIVATE_KEY`: a key registered with
  the AUR account that owns the package

The AUR downloads release assets, so the repository has to be public.
