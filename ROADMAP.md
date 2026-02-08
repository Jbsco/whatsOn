# Roadmap

## Phase 1: Foundation — COMPLETE

Core domain models, media indexing (FFmpeg + SQLite), schedule generation
engine, YAML configuration, CLI, and demo mode.

## Phase 2: Player Backend — COMPLETE

Working video playback via web streaming and native player.

| Task | Status | Description |
|------|--------|-------------|
| 2.1 Web Interface | Complete | Axum server, HTML/CSS/JS frontend, TV Guide, REST API, WebSocket |
| 2.2 Shared State | Complete | SharedAppState, broadcast channels, thread-safe playback state |
| 2.3 Schedule Executor | Complete | Long-running tokio task maintaining "now playing" per channel. Deterministic: config + wall clock = current block + offset |
| 2.4 Demo Test Card | Complete | SMPTE color bars test card in demo mode with live program info overlay |
| 2.5 Web Media Streaming | Complete | ffmpeg transmux (MKV/AVI/etc. → fMP4, `-c copy`), live offset seeking, `GET /api/stream/:channel_id` |
| 2.6 WebSocket Broadcasting | Complete | Executor state transitions, channel subscriptions, auto-reconnect with backoff |
| 2.7 Native Player Backend | Complete | MPV IPC backend + PlayerBackend trait, feature-gated (`--features native-player`). Not yet wired to executor or CLI — groundwork for Phase 3 desktop target |
| 2.8 Testing and Polish | Complete | 39 tests, 0 warnings, lint enforcement |

### Deployment Strategy

- **Broadcast TV model**: Channels are always running. No per-user sessions.
  All viewers of a channel see the same content. Clients tune in independently.
- **Deterministic scheduling**: Config + wall clock = current position.
  Server restart resumes immediately. No state file needed.
- **Web path**: HTTP pages, WebSocket for live updates, `/api/stream/:channel_id`
  for video (ffmpeg transmux to fragmented MP4, no re-encoding).
- **Native path**: Reads files from disk directly. Feature-gated. Independent of web.
- **Coexistence**: Both paths observe the executor. Neither owns playback.

## Phase 3: Frontend Rewrite (Dioxus)

Replace vanilla JS + Askama templates with Dioxus for both web (WASM) and
native desktop from a single Rust codebase.

- Shared types with backend (no JS, no template engine)
- TV Guide, channel viewer, player, and config components
- WebSocket integration via Dioxus signals
- Desktop target with embedded video (replaces need for separate native GUI)
- Migration: Askama templates replaced incrementally, JS files removed

## Phase 4: Extended Features

- **EPG Data Import**: XMLTV format, episode metadata enrichment
- **Dynamic Schedule Updates**: Hot-reload config, file watcher, client notification
- **Commercial Configuration**: Directory-based pool selection, repetition
  avoidance, timing controls, ability to disable per-channel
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
