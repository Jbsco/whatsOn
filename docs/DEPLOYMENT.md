# Deployment

whatsOn deploys as a single binary that serves its web frontend and streams
media over HTTP on the local network. This describes the **release-directory**
deploy model used for a self-hosted server, plus notes toward an eventual AUR
package.

## Design goals

- **Config safety is absolute.** Configuration (`/etc/whatson/`) and the
  database (`/var/lib/whatson/`) live *outside* the release tree. Deploys and
  rollbacks only ever write under `/opt/whatson/releases/<version>/`, so a
  user's configured channels can never be lost to an upgrade.
- **Repeatable, atomic upgrades.** Each deploy is a fresh versioned directory;
  going live is a single atomic symlink flip. Rollback is the same flip in
  reverse.
- **Build where it's fast, run where it's steady.** The optimized build
  (Rust + `dx`) happens on a build machine; the server needs no toolchain —
  only the binary and the WASM dist are shipped.

## Layout

```
/opt/whatson/
  releases/
    <version>/            # git describe or short SHA
      whatson             # release binary
      web/                # WASM frontend (index.html, assets/, wasm/)
  current -> releases/<version>   # atomic symlink; what the service runs

/etc/whatson/channels.yaml        # config — never touched by deploy/rollback
/var/lib/whatson/whatson.db       # database — never touched by deploy/rollback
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
only if it does not already exist**. It grants the deploy user ownership of
`/opt/whatson` so subsequent pushes need no root. Override the accounts with
`WHATSON_USER=` and `DEPLOY_USER=`.

## Deploy / upgrade (from the build machine)

```bash
packaging/deploy.sh            # build → push → flip → restart → prune old
```

`WHATSON_HOST` selects the target (default `nodelab-srv`). The only privileged
step is the final `sudo systemctl restart whatson`, which runs over your own
SSH session. Old releases are pruned to the newest `KEEP_RELEASES` (default 5),
never removing the one `current` points at.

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

## Toward an AUR package (future — not yet published)

The layout is chosen to map cleanly onto a distro package when whatsOn reaches
feature-completeness. A `packaging/PKGBUILD` skeleton captures the intended
mapping (not yet functional):

| deploy model                       | package model                         |
|------------------------------------|---------------------------------------|
| `/opt/whatson/current/whatson`     | `/usr/bin/whatson`                    |
| `/opt/whatson/current/web/`        | `/usr/share/whatson/web/`             |
| `packaging/whatson.service`        | `/usr/lib/systemd/system/whatson.service` |
| `config/channels.yaml` (seeded)    | `/etc/whatson/channels.yaml` (`backup=` in PKGBUILD) |
| `/var/lib/whatson/`                | `/var/lib/whatson/` (`.install` creates it) |

Under the package model, `--web-root /usr/share/whatson/web` replaces the
`/opt/whatson/current/web` path, and upgrades are handled by pacman (config
protected via the PKGBUILD `backup=()` array — pacman's `.pacnew` mechanism —
which is the packaged equivalent of "never clobber the config"). The build
would use a `cargo`+`trunk`/`dx` build in `build()` and stage into `$pkgdir`
in `package()`.
