# Roadmap

## Phase 1: Foundation — COMPLETE

Core domain models, media indexing (FFmpeg + SQLite), schedule generation
engine, YAML configuration, CLI, and demo mode.

## Phase 2: Player Backend — IN PROGRESS

Working video playback via web streaming and native player.

| Task | Status | Description |
|------|--------|-------------|
| 2.1 Web Interface | Complete | Axum server, HTML/CSS/JS frontend, TV Guide, REST API, WebSocket |
| 2.2 Shared State | Complete | SharedAppState, broadcast channels, thread-safe playback state |
| **2.3 Schedule Executor** | **Not started** | **Long-running tokio task maintaining "now playing" per channel. Deterministic: config + wall clock = current block + offset. Foundation for everything below.** |
| 2.4 Demo Test Card | Not started | Static test card image in demo mode with program info overlay |
| 2.5 Web Media Streaming | Not started | `GET /api/stream/:channel_id` with HTTP range requests, MIME detection |
| 2.6 WebSocket Broadcasting | Not started | Wire WebSocket to executor state transitions, channel subscriptions, auto-reconnect |
| 2.7 Native Player Backend | Not started | MPV-based player, reads files from disk, feature-gated (`--features native-player`) |
| 2.8 Testing and Polish | In progress | Executor determinism tests, streaming tests, WebSocket integration tests |

**Dependency graph** — after 2.3, tasks 2.4-2.7 can proceed in parallel:

```
2.3 Schedule Executor
 |
 +-- 2.4 Demo Test Card
 +-- 2.5 Web Media Streaming
 +-- 2.6 WebSocket Broadcasting
 +-- 2.7 Native Player Backend
 |
2.8 Testing & Polish
```

### Deployment Strategy

- **Broadcast TV model**: Channels are always running. No per-user sessions.
  All viewers of a channel see the same content. Clients tune in independently.
- **Deterministic scheduling**: Config + wall clock = current position.
  Server restart resumes immediately. No state file needed.
- **Web path**: HTTP pages, WebSocket for live updates, `/api/stream/:channel_id` for video.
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
