# whatsOn Native Desktop Client — Design & Implementation Plan

This document describes the native desktop client's architecture and the plan
to bring it to feature parity with the browser client while playing full-quality
media (including 4K60 / HDR / HEVC / 10-bit) the browser cannot. It is not yet
implemented; status is tracked in #132.

---

## 1. Overview

whatsOn has a shared Dioxus frontend compiled two ways: `whatson-web` (WASM,
browser) and `whatson-desktop` (a native window via the system webview). Both
render the same `App()` (`frontend/mod.rs`) and talk to the Axum server over
HTTP through `frontend/api.rs`. The desktop bin currently also bundles the
server in-process, and plays video through the webview's `<video>`/MSE — the
same `shell_player.rs` path the browser uses — so it inherits every browser
transcode/MSE limitation and runs on a weaker MSE engine (WebKitGTK) than the
browser client was tuned against.

The native client is redesigned as a **first-class client of the central
server** that plays video with an **embedded native player**. In Plex's terms it
**Direct Plays**: the server serves the *original* file bytes over HTTP, and the
client decodes them locally — HEVC / 10-bit / HDR / 4K60 included — with no
transcode and no change to the source. libmpv (via its render API) is the
selected player backend — see `native-player-backend.md` — behind a
backend-agnostic seam (§4.2), so the decode/render choice never disturbs the UI. The existing ffmpeg stream (`/api/stream`) remains as an optional,
manually selected transcode path. The shared Dioxus UI (guide, queue, config,
now-playing) is reused unchanged; only the video surface and byte source differ
from the browser.

This gives full feature parity with the browser client and adds the content
classes the browser cannot decode at all (where the server would otherwise have
to transcode 4K — expensive, lossy, and without HDR tone-mapping, #131).

---

## 2. Current state (file-referenced)

### 2.1 Binaries & features (`Cargo.toml`)
- `whatson` (`src/main.rs`) — the server (default bin; server-only).
- `whatson-web` (`src/bin/web.rs`) — `dioxus::launch(App)`, built to WASM by
  `dx build --release --platform web --bin whatson-web`.
- `whatson-desktop` (`src/bin/desktop.rs`) — launches the Dioxus desktop app
  and the Axum server in one process (`start_web_server` → config + DB +
  `ScheduleExecutor` + `spawn_server`; then `launch_app_with_config`).
- Features: `desktop = ["dioxus/desktop"]` (wry/webview; webkit2gtk on Linux,
  WebView2 on Windows); `native-player = []` (gates `src/player`).

### 2.2 Shared frontend (`src/frontend/`)
- `App()` (`mod.rs:68`) is the single Dioxus root; it provides contexts
  (`AppConfig`, `ShellPlayerState`, `ConfigDraft`, `IsAdmin`, `KidMode`) and
  mounts `Router::<Route>` (Home, Guide, Channel, Player, Queue, Config).
- `launch_app_with_config` (`mod.rs:120`) sets
  `api::set_api_base_url("http://localhost:{web_port}")`, then `dioxus::launch`.
  This localhost line is where the client's server target is chosen.
- `api.rs` is a shared reqwest client; `api_base_url()` is a `OnceLock` set once
  at startup. It covers channels, schedule, `get_current_playback` (which parses
  `media.path`), `get_queue` (which does not carry a path), library/browse
  (which do), tracks, queue enqueue/remove/reorder/start/pause, and the full
  config API. There is no `advance(uid)` client function — the queue's
  `ended → advance` is done inline in the shell player's JS today.
- `ShellPlayer` (`components/shell_player.rs`) is the browser video path: an rsx
  control bar (channel select, now-playing, audio/subtitle dropdowns,
  expand/stop) plus one persistent `<video>` and a large `document::eval` script
  (MSE, VOD burst-refill, `?start=T` seek sessions, close-resume retry,
  stall/wedge self-heal, and a slot positioner that glues the player onto each
  page's `#player-slot` so it survives navigation). The rsx bar and its state
  signals are reusable; the `<video>` and the script are browser-specific.
- `frontend/websocket.rs` is a polling client, not a socket — the server exposes
  `/ws` + a `broadcast::Sender<StateUpdate>`, but the frontend polls on 3–5 s
  timers. The native client uses the same polling.

### 2.3 Desktop bin (`src/bin/desktop.rs`)
Bundles the in-process server. Under this plan it becomes a pure client: drop
`start_web_server`/`spawn_server`, add a `--server-url` option, and point
`api_base_url` at it.

### 2.4 Native player (`src/player/`) — present but unused
- `backend.rs`: the `PlayerBackend` trait — `play(path, offset_secs)`, `stop`,
  `get_position`, `select_audio_track`, `select_subtitle_track`, `get_tracks`.
- `mpv.rs`: `MpvBackend` spawns `mpv --input-ipc-server=<sock> --start=<offset>
  --no-terminal --force-window=yes <path>` and drives it with one-shot JSON IPC
  (`send_command` writes one line and reads exactly one reply line).
- It builds under `--features native-player` but nothing constructs or calls it,
  and it is minimal. Work it needs: (1) no `pause`/`resume` or `seek` in the
  trait or impl; (2) no event loop — `send_command` is request→single-reply and
  never reads mpv's asynchronous event lines, so queue-advance's `end-file`
  event needs a persistent reader that separates events from replies;
  (3) Unix-socket-only IPC — Windows mpv IPC is a named pipe
  (`tokio::net::windows::named_pipe`); (4) `play` takes `&Path` — Direct Play
  wants a URL source (add `play_source(&str)`); (5) `--force-window` opens mpv's
  own window rather than embedding (see §4.4).

### 2.5 Server, as the client uses it
- Routes (`web/mod.rs`): `/health` (carries `version`, `active_streams`),
  `/api/channels`, `/api/channels/:id/schedule`, `/api/channels/:id/current`,
  `/api/media/:id`, `/api/library`, `/api/browse`, `/api/queue`
  (+ `files`/`order`/`start`/`advance`/`pause`/`diag`/`:uid`),
  `/api/stream/:id`, `/api/stream/:id/tracks`, `/ws`. CORS is permissive, so a
  cross-origin client works. Config and queue-mutation routes sit behind the
  optional management-network fence (#66, off by default).
- A channel is a sequence of per-block files. `ScheduleBlock`
  (`schedule_engine/generator.rs:15`) is `{ start_time, end_time, primary_media:
  MediaItem, fill_media }`; bumps/commercials are inserted as their own blocks,
  and `streaming.rs` streams only `primary_media` — there is no in-stream
  compositing. So a channel resolves to: current block → one file + a wall-clock
  offset, reloading at the boundary.
- `resolve_current_block` (`streaming.rs:319`) maps a channel id (including the
  reserved `queue`) to the block covering now (or the queue head) and its
  `primary_media.path`. This is what `/api/stream/:id` uses.
- `/api/channels/:id/current` (`web/api.rs:216`) returns `{ id, path,
  offset_seconds, duration }`. `/api/queue` (`web/queue.rs:53`) returns
  `{ uid, title, duration_seconds, offset_seconds }` — no path (it stores a full
  `MediaItem` internally; only the response omits it).
- The queue is a single shared `PlaylistQueue` (`shared_state.rs:134`);
  `advance(uid)` is the only forward motion (idempotent by uid), and the playhead
  is client-owned. Any client driving the shared queue moves it for all clients
  (see #120).
- `web/streaming.rs` is the transcode pipeline (one ffmpeg per request; copy when
  safe, else transcode; VAAPI/CPU slots; no HDR tone-mapping, #131).
  `parse_range` (`streaming.rs:85`) exists but no endpoint range-serves a raw
  file yet. `web/browse.rs` has `browse_roots`/`under_root` for path confinement.

---

## 3. Approach

The native client keeps the shared Dioxus UI driving guide/queue/config/schedule
against the central server, and plays video with an embedded native player
opening the original file served over HTTP. libmpv (via its render API) is the
selected backend (`native-player-backend.md`); the player seam is
backend-agnostic (§4.2). Rationale (mpv/libmpv as the backend):

- **Full quality for the hard content.** mpv decodes HEVC, 10-bit, HDR
  (tone-mapped to the display), and 4K60 natively. The server sends the untouched
  bytes — no transcode, no VAAPI/CPU slot, no MSE. The content classes that the
  browser cannot decode at all, and that force expensive lossy 4K transcodes on
  the server, simply play here. This obviates #122/#126/#129/#131 for the native
  client.
- **Content comes only from the central server**, with no client-side media
  mounts — a client needs only network access to the server, which keeps
  deployment uniform across Linux and Windows (no path mapping).
- **Effectively-local feel.** mpv reads the HTTP source with a large read-ahead
  cache, so on the (stable, high-spec) LAN, direct play is seamless and
  full-quality; seek is an HTTP byte-range into the original, fully seekable file.
- **Reuse.** The Dioxus UI, schedule engine, config/queue/schedule APIs, and the
  `PlayerBackend`/`MpvBackend` scaffolding already exist; this is wiring, a small
  server endpoint, and the player additions in §2.4 — not a rewrite.

The bandwidth cost of direct-playing a high-bitrate 4K60 file is carried by the
LAN; wired gigabit is ample. If a link ever cannot carry a file, the optional
transcode path (§4.5) covers it.

**Alternative considered — webview parity.** Keeping `shell_player.rs` in the
system webview and fixing it there was rejected: it inherits every transcode
cost and MSE limitation, WebKitGTK's MSE/codec support is materially weaker than
the browser client's target (HEVC absent, MSE spotty) so the VOD player may not
function, and it cannot play 4K60/HDR at all.

Non-goal: removing or regressing the browser client. The web client keeps its
MSE + `/api/stream` path; the native video path is additive.

---

## 4. Target architecture

```
whatson-desktop  (client of the central server)
├── Dioxus UI  (system webview)          # guide / queue / config / now-playing
│     └── frontend/api.rs → central server over HTTP  (set_api_base_url)
│     └── same shared components as the web client
│     └── ShellPlayer: rsx control bar shared; the <video>+script is replaced on
│         native by an embedded video surface tracked to the page slot (§4.4)
└── PlayerController (native)             # backend-agnostic seam; turns UI
      └── VideoBackend (mpv/libmpv leading) #   intents into backend calls
          plays  http://central/api/raw/{channel}  --start=offset
```

### 4.1 Who decides what plays — everything resolves to `(file, offset)`
- **Channels (broadcast).** The client reads `/api/channels/:id/current` for the
  live `offset_seconds` and points mpv at `…/api/raw/{channel}` with
  `--start=offset`. The server resolves the current block internally (the same
  `resolve_current_block` the stream uses) and range-serves that block's original
  file. At the boundary (offset ≥ duration, or the current media changes) the
  client reopens for the next block. Bumps/commercials are just more blocks.
- **Queue (VOD) & direct files.** The client points mpv at `…/api/raw/queue`; the
  server serves the head's original file. Seek is a native mpv seek → an HTTP
  byte-range into that file; the client owns the playhead. On mpv `end-file` the
  client POSTs `/api/queue/advance` and reopens for the new head. Browsed files
  reach the queue through the existing `enqueue_files` path.
- **Tracks / subs.** `MpvBackend::get_tracks` / `select_audio_track` /
  `select_subtitle_track` map to mpv `track-list` / `aid` / `sid`. The Dioxus
  track dropdowns call these instead of rebuilding a stream URL.

### 4.2 UI ↔ player boundary
A platform-gated player interface the Dioxus UI calls instead of emitting
`document::eval` JS:
- `#[cfg(target_arch = "wasm32")]` → the existing JS/MSE path.
- `#[cfg(not(target_arch = "wasm32"))]` → a `PlayerController` that forwards
  tune/seek/pause/track/advance intents to `MpvBackend`.
`ShellPlayer`'s rsx control bar and signals stay shared; only the effects that
call `document::eval` today (channel-change at `shell_player.rs:129`, track
reloads, the queue-head effect, `ended`, `seeking`, pause) swap to the controller
by cfg. On native the `<video>` and its script are not rendered.

The `PlayerController` is **backend-agnostic**: it is defined over intents
(tune/seek/pause/track/advance) and a video-surface handle, not over any one
player. mpv is the first backend; an alternative (libmpv's render API,
GStreamer, or a wgpu-composited decoder — §4.4) can replace it behind this trait
without touching the Dioxus UI or the effects above.

### 4.3 Byte source — Direct Play; the source is never degraded
- **Direct Play (always).** `GET /api/raw/{channel_id}` serves the current
  block's / queue head's original file with `Accept-Ranges: bytes` and
  `Range → 206 Partial Content`; mpv opens it, decodes natively, and seeks by
  range. Full quality, 4K60/HDR, zero server transcode. The native client never
  re-encodes, downscales, or re-muxes the source. HDR is passed through and
  rendered by mpv for the display (passthrough on an HDR panel, tone-map to SDR
  on a standard panel) — a display-render choice, not a change to the file.
- **Optional transcode toggle (off by default).** A native-client setting,
  surfaced in the settings panel, routes mpv to the existing
  `/api/stream/{channel_id}` — the exact web transcode pipeline — instead. It
  exists as a manual fallback if a problem appears and as a testing lever to
  compare the native and web paths. There is no automatic switching. Because it
  affects only this client's source, it is a per-device preference, not a shared
  server config field.

### 4.4 Video surface — embedded, persistent, with overlay controls
The native player matches the web client's persistent, embedded player:
- **Embedded surface.** The player renders into the app, not a separate window:
  the native video surface is positioned onto the page's `#player-slot`
  rectangle and tracked through scroll/resize/layout the way the web slot
  positioner tracks the HTML player (reposition on scroll/resize/mutation; hide
  and pause when no slot is present; resume when one reappears). One player
  instance lives for the app's duration, so it persists across tab/route changes.
- **Overlay controls — mpv's OSC.** The in-video controls are mpv's built-in
  on-screen controller (`--osc`, or the `uosc` script for a modern look):
  play/pause, seek bar, volume, fullscreen, drawn on the player's own surface,
  **auto-hiding when the cursor is idle** and **scaling with the surface**. This
  is the direct analog of the browser's native `<video>` controls the web client
  uses — parity with no compositing or refactor. A whatsOn-styled HTML/CSS
  overlay composited over the video (via Dioxus 0.7's transparent child-window
  layering) is held as a **future extension** — a bounded addition, not a
  rewrite — to pursue only if a specific control or design need arises that the
  OSC cannot meet. Either way the Dioxus shell bar around the slot keeps channel
  select, now-playing, track dropdowns, and expand/stop. Fade-on-idle and smooth
  scaling come from the OSC; the only tracking subtlety is the video surface
  following the HTML slot rectangle during fast scroll/resize (§7).
- **Seek bar by content.** The queue is VOD → full seek bar (drag = mpv seek).
  Channels are broadcast/wall-clock → seek suppressed, matching the browser
  (which has no channel seek).
- **Approach (selected — see `native-player-backend.md`).** Embedding a native,
  persistent, hardware-decoded video layer under a UI is a solved problem in
  comparable systems (Plex, Jellyfin, and others); the goal was to choose the
  cleanest approach for Rust/Dioxus, not to invent one. Candidates: an **overlay native
  window** tracked to the slot (works with any backend — the reliable baseline;
  a child window via `--wid`/HWND on Windows and X11, XWayland or a separate
  window on Wayland); **libmpv's render API** or a **GStreamer GL sink**
  rendering into a surface the app composites (true embedding); or compositing
  into a **Dioxus native (wgpu) renderer** if the UI moves off the webview (most
  integrated). The player seam (§4.2) is unchanged whichever wins.

### 4.5 Cross-platform (Linux — Manjaro/Arch, Ubuntu — and Windows 10)
- The selected libmpv backend is in-process (no IPC). The subprocess fallback's
  IPC is per-OS — a Unix socket on Linux, a named pipe on Windows — cfg-gated in
  `MpvBackend` if that path is used.
- The Dioxus UI runs on WebKitGTK (Linux) and WebView2 (Windows); WebView2 is the
  stronger engine, so the Linux WebKitGTK path is the one to exercise.
- Direct Play needs only network access to the server on any OS — no mounts, no
  path mapping.
- mpv is a runtime dependency: `pacman -S mpv` (Arch/Manjaro), `apt install mpv`
  (Ubuntu), a bundled `mpv.exe` or scoop/choco on Windows.
- Packaging builds on the existing `packaging/PKGBUILD.skel` (Arch) plus a
  deb/AppImage (Ubuntu) and a Windows bundle.

### 4.6 Server additions
Additive; the web streaming path is unchanged.
1. **Direct Play endpoint** — `GET /api/raw/{channel_id}`: reuse
   `resolve_current_block` (same module) for the current block's / queue
   head's `primary_media.path`, then range-serve that file (`Accept-Ranges`,
   `Range → 206`, using `parse_range` or tower-http `ServeFile`; Content-Type via
   `mime_from_path`). Serving channels and the queue through the same channel-id
   resolution means no path exposure or queue-response change is needed. Wrap the
   in-flight request in a `StreamGuard` so Direct Play viewers count toward
   `active_streams` (so the deploy guard sees them).
2. **`advance(uid)` client function** in `frontend/api.rs` (POST
   `/api/queue/advance`) — the native client needs it; no server change.
3. **Optional, for gapless/precise channels** — add `path`/`id` to `BlockApiInfo`
   in `/api/channels/:id/schedule` so the client can resolve the current block
   exactly and preload the next. Not required for a first version.

With a central host configured (`--server-url`), the native client runs no
server of its own — `desktop.rs` skips `start_web_server`/`spawn_server` and
points `api_base_url` at that host. Without it, the desktop still runs the
bundled server (standalone), which is useful for local development.

### 4.7 Deployment & hygiene

The native client is deployed to a target machine and runs as a client of the
central server (`--server-url`). It must install, run, and uninstall cleanly —
no stray files, temp cruft, or orphaned processes (including no lingering player
process) — consistent with the project's other services. Deploying to a target:
rsync a built package, clone and run an install script, or (proposed) download
it from the web GUI (#134). For testing, the client runs on a workstation and
receives state and Direct Play bytes from the central server; a Windows target
validates the cross-platform path.

---

## 5. Implementation phases

**Phase 0 — Build audit & backend/embedding spike.** Build `--features desktop`
and `--features desktop,native-player`; launch `whatson-desktop` against a real
config; record what renders and every delta. In parallel, run a time-boxed
investigation that selects the video backend and embedding/rendering approach on
measured performance and quality, behind the fixed player seam (§4.2) so the
choice never disturbs the UI:
- *Backends:* mpv via **libmpv** (in-process render + event API — leading), mpv
  as a **subprocess** (the current stub), **GStreamer** (`gstreamer-rs`), or
  ffmpeg-direct (`ffmpeg-next`).
- *Embedding:* an overlay native window tracked to the slot (baseline);
  render-to-texture composited via libmpv's render API or a GStreamer GL sink;
  or compositing into a Dioxus native (wgpu) renderer.
- *Criteria:* 4K60 hardware decode and CPU/GPU overhead; HDR/subtitle/color
  fidelity; embedding cleanliness and persistence across tabs; cross-platform
  parity (Linux X11/Wayland, Windows); Rust-binding maturity.
Acceptance: the desktop bin builds and launches a window; the native-player
feature builds; a written decision — chosen backend + embedding approach. This
decision is recorded in `native-player-backend.md`: libmpv via its render API,
drawing into an app-owned GL surface layered with the webview, with the mpv
subprocess as an X11/Windows bring-up fallback.

**Phase 1 — Client of central + Direct Play endpoint.** Add `server_url` to
`frontend::AppConfig` (and a `--server-url` arg); set `api_base_url` to it in
`launch_app_with_config`; remove the bundled server from `bin/desktop.rs`. Add
the `/api/raw/{channel_id}` range-serve endpoint and route it. Add the
`advance(uid)` client function. Acceptance: `whatson-desktop --server-url …`
shows the live guide/queue/config with no local server; a ranged GET on
`/api/raw/<channel>` returns `206`; `mpv …/api/raw/queue` plays a queued item.

**Phase 2 — Playback core (chosen backend).** Using the backend chosen in Phase 0
(described here for mpv), extend `PlayerBackend`/`MpvBackend` with `pause`/`resume`,
`seek`, a URL source, and an `ended`/end-of-file signal — for the mpv subprocess
that means an event loop over the IPC socket (reading its async event lines,
separate from command replies) and cfg-gated transport (Unix socket / Windows
named pipe); libmpv or GStreamer would provide the same via their event APIs.
Build the `PlayerController` (owns the backend in its own task; the UI sends
intents over a channel). cfg-gate the `ShellPlayer` effects to
drive it: channel tune → `/current` offset → open `…/api/raw/{ch}`; boundary
reload; queue head → open `…/api/raw/queue`; seek → mpv seek; pause; ended →
advance → reopen. A plain mpv window is acceptable at this phase to prove the
semantics. Acceptance: each channel type plays at the live offset and rolls over
at boundaries; a queue plays/seeks/pauses and advances item-to-item; a 4K60
HEVC/HDR title Direct Plays with no server transcode and no buffering on the LAN;
seeking is instant.

**Phase 3 — Embedded persistent player + parity.** Replace the plain window with
the embedded, slot-tracked surface using the approach chosen in Phase 0, with
overlay controls (§4.4), persisted across tabs, with the VOD seek bar for the
queue and no seek for channels. Complete UI
parity: track dropdowns → mpv `aid`/`sid`; now-playing + guide status panel from
the polled state; config editor, snapshots/export, kid mode, mature filter,
channel builder — all shared UI, against the central server. Acceptance: the §6
matrix is green; the content classes the browser cannot play (HEVC, HDR, 4K,
Hi10P) play correctly; the player behaves like the web client's persistent
embedded player.

**Phase 4 — Performance, robustness & packaging.** mpv hardware decode
(`--hwdec=auto-safe`), a tuned read-ahead cache, HDR passthrough/tone-map
configuration, gapless block transitions (`loadfile append`), mpv-subprocess
crash/respawn resilience, the optional transcode toggle (§4.3), and packaging
(Arch/deb/AppImage/Windows, with mpv declared). Acceptance: sustained playback
across many boundaries with no orphaned mpv processes; hardware decode confirmed;
a clean packaged launch per platform.

---

## 6. Web → native parity

| Web feature | Web mechanism | Native (mpv Direct Play) |
|---|---|---|
| Channel playback | `/api/stream` ffmpeg, wall-clock, paced | open `…/api/raw/{ch}` `--start=offset`; re-resolve at the boundary |
| Queue VOD seek | `?start=T` MSE sessions + burst-refill | native `mpv seek` = HTTP byte-range into the file |
| Queue advance | client `ended` → `advance(uid)` → new session | mpv `end-file` → `advance(uid)` → reopen `…/api/raw/queue` |
| Pause | `video.pause()` | mpv `pause` |
| Persistent player across tabs | one slot-positioned `<video>` | one mpv surface glued to `#player-slot` |
| In-video controls | native `<video controls>` overlay | mpv OSC (play/seek/volume/fullscreen) |
| Audio/sub tracks | rebuild stream URL with `?audio=`/`?sub=` | mpv `aid`/`sid` |
| HEVC / AV1 | must transcode to h264 | play directly |
| 10-bit / Hi10P | must transcode to 8-bit (#122/#129) | play directly |
| 4K60 high-bitrate | not viable (no browser decode; 4K transcode stalls) | play directly, native/HW decode |
| HDR | broken — no tone-map (#131) | mpv tone-maps or passes through |
| Guide / status / config / kid mode | shared Dioxus + HTTP API | same shared UI + API |

On the optional transcode path (§4.3) the hard content still transcodes
server-side — that path is the existing browser pipeline, used only when
selected.

---

## 7. Risks & non-goals
- **Embedding is a selected, solved approach (`native-player-backend.md`), not a
  blocker.** A native, persistent, hardware-decoded video layer under a UI is
  solved in comparable systems (Plex, Jellyfin). libmpv renders into an app-owned
  GL surface layered with the webview and tracked to the slot; the seam (§4.2)
  stays backend-agnostic. Real wrinkles: the surface tracking the slot rectangle
  during fast scroll (best-effort), z-order (HTML can't draw over the video
  region), and Wayland/driver EGL edges. Staged: prove playback (Phase 2) before
  embedding (Phase 3).
- **Backend integration.** libmpv's in-process client API supplies
  command/property/event access directly, so the render loop and surface
  compositing are the main integration work; the subprocess fallback's
  socket-event-loop concern applies only if that path is used.
- **LAN bandwidth for 4K60.** Direct Play needs the link to carry the file's
  bitrate; wired gigabit is ample. The optional transcode path covers a link that
  cannot.
- **Two video paths to maintain** (web MSE + stream; native mpv + Direct Play),
  mitigated by the §4.2 cfg seam.
- **Shared queue** — any client driving the shared queue moves it for all clients
  (#120); the native client is one more controller until #120's per-session model
  lands.
- **mpv is a runtime dependency**.
- **Non-goals:** replacing the browser client; a standalone/second server
  instance; client-side media mounts.

---

## 8. Key decisions
- The native app is a client of the central server, not a standalone instance;
  it runs no server of its own.
- Video decodes in an embedded native player behind a backend-agnostic seam —
  libmpv via its render API is the selected backend (`native-player-backend.md`),
  with the mpv subprocess as a fallback — not the webview MSE path.
- Bytes come from the server by HTTP Direct Play of the original file; the source
  is never degraded. HDR is passed through and rendered for the display.
- The player is embedded in the page and persists across tabs, with mpv OSC
  overlay controls (fading, resizing); the queue has a VOD seek bar, channels
  have none. A whatsOn-branded HTML overlay is a future extension only if a need
  arises the OSC cannot meet.
- The web transcode path (`/api/stream`) is available only as an optional,
  non-default per-client toggle.
- Target platforms: Linux (Manjaro/Arch, Ubuntu) and Windows 10.

---

## 9. Code map
- `bin/desktop.rs` — bundles the server today; becomes a pure client (Phase 1).
- `frontend/mod.rs:120` `launch_app_with_config` — where the server target is set.
- `frontend/api.rs` — shared reqwest client; gains `advance(uid)`.
- `frontend/components/shell_player.rs` — the browser video path; its rsx bar is
  shared, its `<video>` + script are cfg-gated out on native.
- `src/player/{backend,mpv}.rs` — the mpv backend; additions in §2.4.
- `web/streaming.rs:319` `resolve_current_block` and `:85` `parse_range` — reused
  by the `/api/raw` endpoint; `web/browse.rs` `browse_roots`/`under_root` for path
  confinement; `web/mod.rs` route table.
- `schedule_engine/generator.rs:15` `ScheduleBlock` — one file per block; bumps
  are separate blocks. `Cargo.toml` — the `desktop` and `native-player` features.
- Issue: #132.
