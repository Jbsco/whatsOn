# whatsOn

A television broadcast station emulator: point it at a local media library
and it runs channels you program yourself, the way a TV station would, with a
program guide, a browser client, and native desktop clients that play at
original quality.

whatsOn turns a carefully kept library into a broadcast-style experience
without getting in the library's way: files are never renamed, moved, or
re-encoded, and everything serves over the local network to any device with
a browser. Program serialized shows into weekly timeslots, run movie
marathons and re-runs, anchor a broadcast day the way linear television
does, or skip the schedule and queue anything from the library for immediate
VOD watching.

![Channel guide: four channels in a timeline grid, with Channel 1 tuned in the preview player](docs/screenshots/guide.png)

## How it works

Channels are defined in YAML (or built in the web UI). The schedule engine
derives the current program for every channel from the configuration and the
wall clock alone, so playback is deterministic: all viewers of a channel see
the same content, restarts resume mid-program, and generated schedules persist
across restarts. Between programs, channels can insert bumps and commercials
from configurable pools.

The server indexes media with ffprobe into SQLite, serves the guide and APIs,
and streams video two ways: transmux or transcode to fragmented MP4 for
browsers, and byte-range Direct Play of the original file for the native
clients.

## Features

Channels and scheduling:

- Three channel templates: `serialized` (weekly lineup with per-day show
  lists and an optional broadcast-day anchor time), `marathon` (sequential
  episodes, in listed or rotated order), and `movies` (variable-length
  features with duration bounds).
- Fixed block durations or `"auto"`, which sizes each block to its file for
  gap-free playback.
- Commercial and bump insertion with `random`, `weighted`, `themed`, or
  `sequential` pool strategies, deduplication windows, and show-affinity
  selection: a bump that references the upcoming show is preferred at that
  junction, and bumps for unrelated shows are excluded.
- Media sources are directories (with patterns and excludes), individual
  files, or `.m3u`/`.mpcpl` playlists that scope a source to a curated set.
- Per-channel default audio and subtitle languages, a mature flag with a
  client-side kid mode, and optional per-channel transcode resolution.

Library:

- Incremental indexing: new files are probed, vanished files pruned, and a
  daily timer plus a startup backfill keep the index current. Re-indexing
  applies to schedules live, without a restart.

Watching in a browser:

- MSE-based player with automatic codec handling per file: compatible media
  is transmuxed (no re-encode), everything else is transcoded, VAAPI-
  accelerated with CPU fallback, including subtitle burn-in.
- HDR sources (HDR10 and HLG) are tone-mapped to SDR for the browser, at
  1080p or below.
- Audio and subtitle track selection, with the channel's configured languages
  applied by default.
- An ad-hoc queue: browse or search the library, queue anything, and watch it
  as VOD with a native seek bar, skip, reorder, and remove. Queue playback
  self-heals from stalls and decode errors. A server restart keeps the queue:
  it comes back paused, and its first item resumes where it was. Each device
  has a queue of its own, and one named "Everyone" is shared by all. A device
  can join another device's queue and watch along: one of them drives, the
  others follow its position, and the driver can hand control over.

![Queue page: a library search for "sitcom" beside a queue of six items, the first one playing](docs/screenshots/queue.png)

Watching with the native desktop client (Linux and Windows):

- A client of the central server: `whatson-desktop --server-url <server>`
  drives the same channels, guide, queue, and configuration as the browser.
- Direct Play: the server range-serves the original file bytes and mpv
  decodes them locally, so HEVC, 10-bit, HDR, and high-bitrate 4K play at
  full quality with no server transcode.
- Linux embeds libmpv through its render API into a GL surface inside the
  app window; Windows embeds a bundled mpv in a child window. Both use
  hardware decode where safe.
- mpv's on-screen controller, adapted per content type: broadcast channels
  drop the transport controls (pause, seek, skip) that would break
  wall-clock playback; the queue keeps the full set.
- App-owned fullscreen, persistent window geometry, an idle-hiding cursor,
  and one-click self-update from the server with an automatic restart.

![Linux desktop client playing Channel 1, with the broadcast layout of the on-screen controller](docs/screenshots/native-client.png)

Operations:

- A configuration GUI: channel builder with hover help on every field,
  validation, slug-resolution preview against the indexed library, config
  snapshots and export, and one Apply button that saves a change and
  restarts the server once nobody is watching.
- Capacity self-test: say how many hardware and software encodes the server
  should run at once, and it measures its encoders and sets its limits, or
  reports how many it can run. Viewers of one channel can share one encode.
- Optional current weather on the guide page, from Open-Meteo: off by
  default, set up in the config file or the GUI with a place search.
- `/health` reports build identity, active viewers (stream sessions plus
  viewing leases), channel count, and library freshness; deploy
  tooling refuses to restart the service while anyone is watching.
- The server offers version-matched native client artifacts with copy-able
  install one-liners, and clients surface available updates within seconds.
- Release-directory deployment with an atomic symlink flip and rollback;
  every merge to main publishes a rolling release.

![Home page: channel cards, server and library status, and the Linux and Windows install lines](docs/screenshots/home.png)

## Quick start (server)

### Arch Linux (AUR)

The AUR package [`whatson-bin`](https://aur.archlinux.org/packages/whatson-bin)
installs a whole deployment from release builds: server, web frontend, the
native client downloads it offers, systemd units and a service account.

```sh
yay -S whatson-bin
```

Or by hand:

```sh
git clone https://aur.archlinux.org/whatson-bin.git
cd whatson-bin
makepkg -si
```

After installing, edit `/etc/whatson/channels.yaml` for your library (a
minimal channel is shown below), check it and start the units:

```sh
whatson --config /etc/whatson/channels.yaml --check-config
sudo systemctl enable --now whatson.service whatson-index.timer
```

Open `http://<server>:3000`. The units wait for `/media`; a library mounted
elsewhere needs a drop-in. See
[docs/DEPLOYMENT.md](docs/DEPLOYMENT.md#arch-linux-package) for that and for
what the package sets up.

With a server running, the easiest way to install the native client on a
Linux or Windows machine is from that page, in a browser on that machine: its
home page has a copy-able install line for each platform. See
[Native desktop client](#native-desktop-client).

### From source

Requirements: the Rust toolchain (`rust-toolchain.toml` pins the version),
`ffmpeg`/`ffprobe` on PATH, and the [Dioxus CLI](https://dioxuslabs.com)
(`cargo install dioxus-cli`) for the web frontend.

```sh
# Build the server and the web frontend
cargo build --release --bin whatson
dx build --release --platform web --bin whatson-web

# Define channels (see docs/CONFIG_REFERENCE.md), validate, run
./target/release/whatson --config config/channels.yaml --check-config
./target/release/whatson --config config/channels.yaml
```

Open `http://localhost:3000` (or `--web-port` to change it). Media indexes
automatically at startup; `--index-only` runs an index pass by hand.

### A minimal channel

```yaml
channels:
  - id: "evening-block"
    name: "Evening Block"
    audio_language: "jpn"
    subtitle_language: "eng"
    template:
      type: serialized
      block_duration: "30m"
      schedule_start: "18:00"
      schedule:
        monday: ["show-a", "show-b"]
        tuesday: ["show-c", "show-d"]
    media_sources:
      - path: "/media/shows"
        recursive: true
    commercials:
      strategy:
        type: random
      pools:
        - path: "/media/bumps"
```

Show names resolve against the library by normalized directory matching;
the Config page's slug preview shows exactly what each name matches. See
[docs/CONFIG_REFERENCE.md](docs/CONFIG_REFERENCE.md) for every option.

### macOS

macOS is a build-from-source platform: no macOS binaries are published. The
steps above apply, with `ffmpeg` from Homebrew (`brew install ffmpeg`). CI
builds the server, the web frontend and the desktop client on Apple Silicon
and checks that the server serves. It has not been tried on a real Mac, and
the desktop client has no embedded video there yet. Status and open work are
in [#264](https://github.com/Jbsco/whatsOn/issues/264). Reports from macOS
are welcome there and will be worked.

## Native desktop client

The easiest install is from a running server: the home page provides a
copy-able one-liner for each platform, bound to that server.

```sh
# Linux (needs mpv/libmpv from the system package manager)
curl -fsSL http://<server>:3000/install.sh | sh
```

```powershell
# Windows (mpv is bundled; needs the WebView2 runtime, present on
# current Windows 10/11)
irm http://<server>:3000/install.ps1 | iex
```

Both install a menu entry wired to the server and keep themselves current
through the in-app update button. To run a client by hand:

```sh
whatson-desktop --server-url http://<server>:3000
```

Without `--server-url` the desktop binary runs a bundled server as a local
standalone instance, which is useful for development.

The Linux client is built on Arch and bundles `libxdo`, so one archive serves
Arch-family systems and Ubuntu 24.04. CI installs it in a clean Ubuntu 24.04
container and starts it there. Nobody has tried its window or video output on
Ubuntu yet: reports are welcome as issues.

## Architecture

- Core domain: typed channel, media, and schedule models (`src/core/`).
- Indexer: ffprobe metadata into SQLite, incremental (`src/indexer/`).
- Schedule engine: deterministic generation and execution; the current block
  is a pure function of config and clock (`src/schedule_engine/`).
- Web: axum APIs, MSE streaming pipeline, Direct Play range serving, client
  artifact distribution (`src/web/`).
- Frontend: one Dioxus codebase compiled for the browser (WASM) and the
  desktop shell (`src/frontend/`).
- Native player: libmpv render embed (Linux), mpv subprocess over JSON IPC
  (Windows), behind a shared facade (`src/player/`).

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) covers the design in depth;
[docs/DEPLOYMENT.md](docs/DEPLOYMENT.md) covers releases, deploys, and client
distribution; [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) separates
media defects from pipeline bugs when playback misbehaves.

## Development

```sh
bash ci/check.sh
```

The gate runs formatting, clippy with warnings denied, the test suite, a
type-check for both Apple targets, and the WASM build; CI runs the identical
script, plus release builds of both native clients. Native-player code paths build with
`cargo clippy --bin whatson-desktop --features desktop,native-embed`
(Linux embed) and cross-compile for Windows with `cargo xwin`.

## License

whatsOn is free software, licensed under the
[GNU Affero General Public License](LICENSE), version 3 or (at your option)
any later version. Copyright (C) 2022-2026 Jacob Seman.

Releases through v2.0.56 were published under the MIT License and stay
available under it. Contributions come in under the MIT License; see
[CONTRIBUTING.md](CONTRIBUTING.md).

Distributed artifacts include third-party components under their own
licenses, with texts vendored in-tree and shipped alongside the binaries
(`THIRD-PARTY-LICENSES.txt` in each release artifact):

| Component | License | Where |
|---|---|---|
| mpv on-screen controller (`osc.lua`) | GPL-2.0-or-later | vendored at [`assets/osc/`](assets/osc/), embedded in the desktop binaries |
| mpv (bundled player build) | GPL | Windows artifact only, from [mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake) |
| mpv/libmpv (system) | GPL-2.0-or-later | runtime dependency of the Linux client, not distributed |
| Noto Emoji television icon | Apache-2.0 | vendored at [`assets/icon/`](assets/icon/) |
| libxdo (from xdotool) | BSD-3-Clause | Linux artifact only, under `lib/`; text vendored at [`assets/libxdo/`](assets/libxdo/) |
