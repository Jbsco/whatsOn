# whatsOn Architecture

## Overview

whatsOn is a single Rust crate that builds three binaries from shared code:
`whatson` (the server), `whatson-web` (the browser frontend, compiled to
WASM), and `whatson-desktop` (the native desktop client). The server owns
scheduling, indexing, streaming, and configuration; both clients render the
same Dioxus component tree and drive the same HTTP API.

```
+------------------------------------------------------------------+
|                        Clients                                   |
|  Browser (Dioxus WASM)          |  Desktop (Dioxus + native mpv) |
|  MSE player over /api/stream    |  Direct Play over /api/raw     |
+------------------------------------------------------------------+
|                Web / API layer (axum)                            |
|  guide, queue, config, health, streaming, Direct Play,           |
|  client artifact distribution, install scripts                   |
+------------------------------------------------------------------+
|                Schedule engine                                   |
|  generation (templates, bumps), deterministic executor,          |
|  warm-start schedule persistence                                 |
+------------------------------------------------------------------+
|                Indexer                                           |
|  ffprobe metadata -> SQLite, incremental scans, media cache      |
+------------------------------------------------------------------+
|                Core domain                                       |
|  channel/media/schedule types, commercial selection, timing      |
+------------------------------------------------------------------+
```

## The broadcast model

Channels behave like broadcast television: they are always progressing in
time, whether or not anyone is watching. Progression is purely
computational; an idle channel reads no media, streams nothing, and
transcodes nothing, so idle channels cost no disk activity or encoder work.
ffmpeg processes and file reads exist only while a viewer is connected. The
current program for a channel is a pure function of the configuration and
the wall clock, computed by the schedule executor. There are no per-viewer channel sessions; every viewer of a
channel sees the same content at the same offset, and restarting the server
resumes mid-program with no state file.

With `app.transcode.share_channel_encodes` on, viewers of one channel who
need a transcode read from one ffmpeg (`src/web/shared_encode.rs`). A hub
splits its fragmented MP4 into header and fragments and keeps the last few.
Each viewer gets fragments from a recent key frame on, with decode times
moved to start at zero.

The ad-hoc queue is the deliberate exception: a VOD playlist
(`shared_state.rs`, `PlaylistQueue`) where the playhead belongs to the
client. Items advance only on a reported end or an explicit skip, never on
the wall clock. Each client also has a session of its own with its own queue
(`src/web/sessions.rs`): every queue endpoint and the queue stream take
`?session=<client id>`, and without it they mean the queue that everyone
shares, which is the session named "Everyone". Client sessions with items
are kept in `sessions.json` for thirty days after their last use.

A client makes its id once and keeps it in local storage with its nickname
and its choice between its own queue, the default, and "Everyone".

A client says every five seconds which session it is in
(`POST /api/sessions/present`). While anyone is present in a client's
session, only its driver changes that queue: whoever has been there longest,
until the driver hands off to another member. Changes from other clients
are refused with status 403. The driver's player reports its position
(`POST /api/queue/seek`), so what the server gives followers is the driver's
playhead. "Everyone" has no driver.

In the web client a follower's player is kept on that position: more than
six seconds apart, it opens the stream again there. Its queue page turns its
controls off and names the driver. The driver's page lists who else is there,
each with a button to hand control over. Native clients do not list other
devices' queues yet.

Each change to the queue is saved to `queue.json` beside the
database, and a playing queue saves its position every ten seconds. A
restart brings the queue back paused, so nothing plays until someone
presses start, and the head resumes from its saved position.

## Core domain (`src/core/`)

- `types.rs`: newtype IDs (`ChannelId`, `MediaId`, `BlockId`), weekdays,
  media classification, timing strictness.
- `channel.rs`: channel configuration. Templates are an internally tagged
  enum: `serialized` (per-weekday show lists, optional `schedule_start`
  broadcast-day anchor), `marathon` (sequential episodes, `listed` or
  `rotate` order), `movies` (duration-bounded features). Channels carry
  optional default `audio_language`/`subtitle_language`, a `mature` flag,
  per-source `exclude` narrowing, and commercial configuration
  (pool strategies, deduplication, `show_aliases` for bump affinity).
- `media.rs`: media items and sources. A source is a directory (with
  patterns and excludes), a single file, or an `.m3u`/`.mpcpl` playlist
  that scopes the source to its entries by basename.
- `config.rs`: the YAML root (`channels`, `app`, `media_paths`), strict
  deserialization (unknown keys are rejected), and config-lint warnings
  used by `--check-config` and the config API.

## Indexer (`src/indexer/`)

ffprobe-backed metadata extraction into SQLite. Indexing is incremental:
new paths are probed, vanished paths pruned, and `--index-full` re-probes
everything for in-place file replacements. A startup backfill and a
packaged daily timer keep the index current, and a completed index run
nudges the executor to regenerate schedules live, so new media never
requires a restart.

Request paths never scan the database: the indexed library is held in an
in-memory media cache on shared state, loaded lazily and refreshed on the
same signals that refresh schedules.

## Schedule engine (`src/schedule_engine/`)

- `generator.rs` turns a channel's template into a day of blocks. Show
  slugs resolve against the library by normalized name matching (exact
  beats prefix beats substring), and each airing of a show advances one
  episode deterministically. On fixed grids, overnight wraps of the
  lineup are reruns rather than new airings. With `block_duration:
  "auto"`, blocks chain sized to each file, which makes dead air
  structurally impossible; every wrap of the lineup keeps advancing, and
  bump insertion places one pool item between programs on these chains.
- `bumps.rs` classifies bump files by show affinity (direct name, configured
  aliases, and a best-effort acronym) and selects at each junction with a
  hard rule: a bump affine to a show that is not adjacent never airs there.
- `executor.rs` is the single authority on "what is playing now": a
  long-running task that derives the current block per channel from config
  plus clock, caches generated schedules by day, persists them (with a
  build, config and library fingerprint) so restarts warm-start instantly,
  and broadcasts state transitions. A new build regenerates once on its
  first start.

## Web and API layer (`src/web/`)

axum routes split into an open watch surface (guide, schedule, queue reads,
streaming, Direct Play, health, client downloads) and a mutation surface
(config edits and apply, queue changes) that an optional
`management_networks` fence can restrict; accounts are the planned
mechanism beyond it.

- `api.rs`: channels, schedules, current-playback, health. `/health`
  carries the build identity, active-viewer count, and library freshness.
- `queue.rs`: the shared queue (list, enqueue by search or browse, reorder,
  remove, start, advance) plus a client diagnostics sink.
- `config_api.rs`: the configuration pipeline: typed GET, validate, save
  (atomic, re-parsed before replacing, timestamped snapshots kept), and a
  viewer-guarded apply that restarts the service.
- `clients.rs`: version-matched native client artifacts, generated
  `/install.sh` and `/install.ps1` scripts bound to the serving host, and
  outdated-artifact cleanup. The server only ever offers clients matching its own build.
- `streaming.rs`: both video paths (below).
- `websocket.rs`: a `/ws` endpoint over the internal `StateUpdate`
  broadcast. Clients currently poll the REST API on short intervals
  instead; the socket remains available for push-based state.

## Streaming

Browser path (`/api/stream/{channel}`): ffmpeg per request, wrapped in a
`StreamGuard` that counts toward `active_streams`. A probe picks the mode
per file: 8-bit H.264 video with stereo AAC audio is copied (transmuxed to
fragmented MP4); anything else transcodes, VAAPI-accelerated with a
CPU fallback (bounded by semaphores: two VAAPI slots, three CPU slots).
Subtitle burn-in routes to the CPU encoder. Channel streams are paced
slightly above real time so browser buffers stay shallow and connections
stay open across a block. Queue streams are seekable VOD sessions
(`?start=T`) that always transcode; the web player manages them over MSE
with client-side burst refill and self-healing watchdogs.

Text subtitles burn in from small files that `subtitle_files.rs` makes before
a program starts, since ffmpeg's filter reads its whole input first.
`matroska_subtitles.rs` copies a track through a Matroska file's own index,
where that is complete.

Direct Play path (`/api/raw/{channel}`): resolves the channel's current
block (or the queue head) and range-serves the original file bytes, no
transcode. The native player opens this URL and seeks by HTTP range.
Because a Direct Play client's transfers finish long before playback does,
native clients hold a viewing lease (`POST /api/viewing/{uid}`, renewed
while playing) that folds into `active_streams`, keeping the status display
and the deploy guard truthful; untagged consumers still count while bytes
move. The web queue player holds the same lease while a started queue's
head is loaded in an on-screen player, since burst refills leave no stream
open between fetches.

## Frontend (`src/frontend/`)

One Dioxus component tree serves both clients: routing, the guide, queue,
config editor, home status panel, and the persistent shell player that
follows a `#player-slot` element across pages. Data flows over the REST API
via `reqwest` on short polling intervals.

The video seam is compile-time: on the web (and plain desktop) the shell
player drives an HTML `<video>` element and its MSE machinery; under the
`native_surface` cfg (Linux `native-embed`, Windows `native-player`) the
`<video>` is not rendered and the same effects drive the native player
through a platform facade. The desktop binary runs as a client of a central
server (`--server-url`) or as a self-contained standalone instance for
development.

## Native player (`src/player/`)

- `native.rs` is the facade the UI calls; both platforms expose the same
  surface (attach, slot tracking, fullscreen state, end-of-file edges,
  playback position, suspend).
- Linux (`embed.rs`): libmpv's render API draws into a `GtkGLArea` floated
  over the webview in the app's own window, tracked to the reported slot
  rectangle. Rendering never blocks for frame target time (the update
  callback drives redraws, and frame swaps are reported back for timing).
  Input over the surface forwards to mpv, which renders the on-screen
  controller in-frame.
- Windows (`win.rs`, `mpv.rs`): a bundled mpv subprocess embeds into an
  input-transparent child window via `--wid`, positioned from the same slot
  reports with a live DPI scale. One persistent JSON-IPC connection routes
  commands and observed properties; the UI captures input over the video
  rectangle and forwards it, and fullscreen is applied by the host window.
- The on-screen controller is mpv's own `osc.lua`, vendored
  (`assets/osc/`) and adapted per content type: broadcast channels drop the
  transport controls that would break wall-clock playback; the queue keeps
  the full set.
- Slotless pages suspend playback entirely (the stream closes and the
  viewing lease ends), and returning to a slot resumes: channels rejoin the
  wall clock, the queue resumes its saved position.
- Self-update runs the server's install script, sanity-checks the new
  binary, and relaunches with a countdown; the Windows installer swaps the
  running executable aside and the client sweeps leftovers at startup.

## Versioning and releases

The build identity is `git describe` (`vX.Y.Z` tags), baked in at compile
time and reported by `/health`, the footer, and artifact names. Every merge
to main tags the next patch version and publishes a rolling release with
both client artifacts and the server payload; deploys use a release
directory with an atomic symlink flip (see `docs/DEPLOYMENT.md`).

## Error handling, async, testing

Errors flow through a single `WhatsOnError` enum. The runtime is tokio;
long-running work (executor, indexing, streaming child processes) lives in
tasks, and ffmpeg children are always reaped. The gate is `ci/check.sh`:
formatting, clippy with warnings denied, the unit test suite, a type-check
for both Apple targets, and the WASM build; CI runs the identical script
plus release builds of both clients.

## Design principles

1. Determinism first: playback state derives from config and clock, never
   from accumulated mutable state.
2. Strong types at boundaries; unknown configuration is rejected loudly.
3. Additive video paths: the browser pipeline and Direct Play coexist
   behind one UI without degrading either.
4. The source is never modified: transcoding is a per-request view, and
   Direct Play serves original bytes.
5. Config safety is absolute: deploys and restarts cannot lose
   configuration or the database.
