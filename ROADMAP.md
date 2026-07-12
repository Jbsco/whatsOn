# Roadmap

## Phase 1: Foundation — COMPLETE

Core domain models, media indexing (FFmpeg + SQLite), schedule generation
engine, YAML configuration, and CLI.

## Phase 2: Player Backend — COMPLETE

Working video playback via web streaming and native player.

| Task | Status | Description |
|------|--------|-------------|
| 2.1 Web Interface | Complete | Axum server, REST API, WebSocket |
| 2.2 Shared State | Complete | SharedAppState, broadcast channels, thread-safe playback state |
| 2.3 Schedule Executor | Complete | Long-running tokio task maintaining "now playing" per channel. Deterministic: config + wall clock = current block + offset |
| 2.5 Web Media Streaming | Complete | ffmpeg transmux/transcode, live offset seeking, `GET /api/stream/:channel_id` |
| 2.6 WebSocket Broadcasting | Complete | Executor state transitions, channel subscriptions, auto-reconnect with backoff |
| 2.7 Native Player Backend | Complete | MPV IPC backend + PlayerBackend trait, feature-gated (`--features native-player`) |
| 2.8 Testing and Polish | Complete | 40 tests, 0 warnings, lint enforcement |

### Deployment Strategy

- **Broadcast TV model**: Channels are always running. No per-user sessions.
  All viewers of a channel see the same content. Clients tune in independently.
- **Deterministic scheduling**: Config + wall clock = current position.
  Server restart resumes immediately. No state file needed.
- **Web path**: Dioxus WASM app, REST API, `/api/stream/:channel_id`
  for video (ffmpeg transmux/transcode to fragmented MP4).
- **Native path**: Reads files from disk directly. Feature-gated. Independent of web.
- **Coexistence**: Both paths observe the executor. Neither owns playback.

## Phase 3: Frontend Rewrite (Dioxus) — COMPLETE

Replaced Askama templates + vanilla JS with Dioxus 0.7 for both web (WASM)
and native desktop from a single Rust codebase.

- Single Rust codebase — no JavaScript in the project
- TV Guide, channel viewer, and player components
- Dioxus desktop app with embedded Axum server + executor
- WASM build via `dx build --platform web --bin whatson-web`
- Automatic codec detection: transmux for compatible media, transcode for
  10-bit video and non-AAC audio
- Video error retry with "Please stand by" overlay
- SPA routing: Axum serves index.html for all unmatched paths

## Phase 3.5: Stability — COMPLETE

Fixed resource leaks causing desktop freeze, added mobile browser video
support, and hardened the streaming pipeline.

- **Resource Leak Fixes**: Three compounding leaks identified and fixed:
  - ffmpeg zombie processes: spawned reaper task (`child.wait()`) for every
    ffmpeg process — SIGPIPE on client disconnect triggers clean exit
  - Orphaned timer tasks: replaced `use_effect` + `spawn` infinite loops
    with `use_future` (lifecycle-aware, dropped on component unmount)
  - Executor shutdown: `CancellationToken` passed to executor `run()` loop,
    cancelled on desktop app close and Ctrl+C
- **MSE Video Player**: Media Source Extensions streaming for universal
  browser compatibility (including Firefox Android over HTTP LAN):
  - Progressive enhancement: try `<video src>` first (fast on desktop),
    fall back to MSE after 3 seconds if `readyState` stays 0
  - Chunked streaming via `fetch()` + `ReadableStream` → `SourceBuffer`
  - Firefox Android workaround: poll `v.buffered` + seek to `currentTime=0`
    to kick decoder when `updateend` never fires
- **Diagnostic Endpoints**: `/test/signal` (fMP4 test pattern) and
  `/test/:channel_id` (plain HTML diagnostic page with fetch/MSE tests)
- **Video Retry Cap**: Error retry capped at 20 attempts with "Please
  stand by" overlay

## Phase 4: Extended Features — IN PROGRESS

### 4.0 Auto Block Duration — COMPLETE

`block_duration: "auto"` for gap-free commercial-free scheduling. When set
to `"auto"`, each block's duration matches the media's actual duration —
no dead gaps, episodes play back-to-back continuously.

- `block_duration` type changed from `chrono::Duration` to
  `Option<chrono::Duration>` in Serialized and Marathon template variants
- YAML `"auto"` deserializes to `None` via `option_duration_serde` module
- Generator uses sequential `block_index` for slot selection when auto,
  time-based `calculate_slot_index` when fixed
- Minimum 30s block duration floor prevents infinite loops
- Guide grid correctly renders proportional blocks sized to actual episode
  lengths — no uniform padding

### 4.0.1 Stream Transitions & Player Fixes — COMPLETE

Seamless episode-to-episode playback and real-time progress tracking.

- **Stream reload on episode end**: `v._reload(newUrl)` JS function handles
  both direct (`v.src`) and MSE (cleanup + new session) paths. `ended`
  event listener waits 1s for executor to advance, then reloads.
- **Error retry fix for MSE**: `onerror` uses `document::eval` to call
  `_reload` instead of relying on Dioxus `src` attribute change (which
  overrode MSE ObjectURLs without re-triggering `onmounted`).
- **Live progress bar**: 1-second `tick` signal via `use_future` drives
  real-time position tracking in Guide status pane and Player info panel.
  Position computed from wall clock (`Utc::now() - block_start`).
- **Duration fix**: Frontend `get_current_playback()` was hardcoding
  `duration_seconds: 1800.0` — now uses actual media duration from API.
- **Cache-Control**: `no-store` header on stream 200 and 204 responses
  prevents browser caching across block transitions.
- **Individual file paths**: `media_sources` path can be a file or
  directory — `scan_source()` auto-detects and returns the file directly
  when given a file path, skipping directory walk and pattern matching.

### Planned

- **Persistent Player Shell** (user-requested, high priority): keep ONE
  always-mounted player across all navigation; the surrounding interface
  transitions and resizes AROUND it (full on /player, docked/PIP on guide,
  home, and queue) instead of killing and recreating the stream per page.
  Requires moving pages under a router `#[layout]` shell (today each page
  mounts its own `Layout`, remounting everything on navigation) plus a
  global player signal (channel, mode) and CSS-driven placement. Fixes the
  whole class of interruptions: guide PIP lacking fullscreen/volume, the
  fullscreen button restarting the stream, mode changes dropping audio
  unlock state.
- **Channel Chat / Watch Parties** (user-requested): chat with other
  viewers tuned to the SAME channel, right in the Player window. Deliberately
  minimal: pick any display name (default to the last one used, e.g.
  localStorage), plain text strings only, per-channel rooms. The WebSocket
  layer and shared state already exist — a `chat` message type keyed by
  channel id plus a small overlay/sidebar in the player shell covers v1.
  LAN-only at first; if the service ever gets secure WAN access, this
  becomes remote "movie/shows night" for distant friend groups — everyone
  watching the same synchronized broadcast schedule with a chat rail, which
  is the strongest possible use of the shared-wall-clock design.
- **Subtitle/Audio Track Detection + UI Selection** (user-requested): the
  server already probes every stream's tracks; expose them (e.g.
  `GET /api/media/:id/tracks` or on the current-block payload) and add a
  dropdown in the player UI to override the channel/queue default per
  session — `?sub=<abs_index>&audio=<abs_index>` stream params piped to the
  existing `-map`/burn-in logic. Handles multi-track releases (Yellow Subs /
  English Subs / Signs) where the language-tag heuristic alone can't know
  which the viewer wants.
- **Full 24-Hour Schedule**: Currently generates ~4 hours ahead; should
  populate the entire day so the guide grid shows complete programming.
- **EPG / Metadata Enrichment**: XMLTV import, episode descriptions,
  season/episode numbers, original air dates. Enriched metadata feeds
  into the status frame (episode info, show descriptions) and guide
  (program details on hover/select).
- **Configuration GUI**: Graphical channel editor — create/edit channel
  YAML from the web or desktop UI. Media source browser, schedule template
  picker, and re-index trigger from the GUI. Eliminates manual YAML editing
  for common tasks.
- **Dynamic Schedule Updates**: Hot-reload config, file watcher, client
  notification. Pairs with the config GUI for live editing.
- **Commercial Configuration**: Directory-based pool selection, repetition
  avoidance, timing controls, ability to disable per-channel.
- **Web Audio/Subtitle Track Selection**: Use ffprobe to resolve
  `audio_language` and `subtitle_language` config fields to track indices,
  then pass to ffmpeg via `-map 0:a:N`. Subtitle extraction to WebVTT
  served via a dedicated endpoint. Config fields already exist on Channel;
  currently used by native MPV player only.
- **Frame-Accurate Stream Seeking**: Re-encode only the initial GOP (from
  preceding keyframe to exact target frame), then copy mode for the remainder.
  Eliminates the current ~2-10s keyframe-snapping imprecision in web streaming
  without full transcoding. Hardware acceleration (VAAPI/NVENC) for the
  re-encode segment.

## Phase 4.5: Code Health

- **Source Audit**: Remove dead code, simplify overly complex paths,
  reduce module coupling. Tease out potential bugs from stale logic
  left over from demo mode removal and frontend rewrite.
- **Refactor for Maintainability**: Consolidate shared patterns, improve
  error handling consistency, ensure all public APIs are intentional.
- **Test Coverage**: Fill gaps in integration testing, particularly
  around streaming lifecycle, executor edge cases, and frontend API client.

## Phase 5: Deployment and Distribution

- Docker (multi-arch) and Docker Compose
- Systemd service and installation script
- Platform packages (deb, rpm, AppImage)

## Scope

This project targets **local network deployment** — a single server process
serving your household. The goal is a focused, well-built TV station emulator
with clean UI, responsive design, and reliable playback. Features are chosen
for practical utility, not breadth.

**Explicitly out of scope**: cloud hosting, mobile-native apps, smart TV apps,
social features, plugin systems, AI/ML features, recording/DVR. The web
interface is responsive and works on mobile browsers — no dedicated mobile
app is needed.
