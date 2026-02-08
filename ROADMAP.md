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
| 2.8 Testing and Polish | Complete | 36 tests, 0 warnings, lint enforcement |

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

## Phase 3.5: Stability and Polish

- **Desktop Crash Investigation**: Desktop app freezes after extended use.
  Likely resource leak (ffmpeg child processes, broadcast channel backpressure,
  or Dioxus event loop interaction). Affects web server stability too since
  they share a process in desktop mode.
- **Status Frame Improvements**: Clock, channel info, and progress panels
  need refinement — live data updates, richer metadata display, and
  potentially weather data integration (real-time or static weather widget).
- **UI Tweaks**: Ongoing layout and visual polish across guide, channel,
  and player views.

## Phase 4: Extended Features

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
