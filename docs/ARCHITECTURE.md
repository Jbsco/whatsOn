# whatsOn Architecture

## Overview

whatsOn v2.0 is built with a modular, layered architecture designed for reliability, performance, and maintainability. The codebase follows Rust best practices with strong type safety and clear separation of concerns.

## Architecture Layers

```
┌─────────────────────────────────────────────────────────────┐
│                     Client Layer                            │
│  Dioxus Web (WASM)           |  Dioxus Desktop (Native)     │
│  (reqwest → REST API)        |  (reqwest → localhost API)   │
├─────────────────────────────────────────────────────────────┤
│                    Web / API Layer                          │
│   (Axum routes, REST API, WebSocket, HTTP streaming)        │
├─────────────────────────────────────────────────────────────┤
│                   Schedule Engine Layer                     │
│  (Generation, gap resolution, executor, playback state)     │
├─────────────────────────────────────────────────────────────┤
│                    Indexer Layer                            │
│    (Media scanning, metadata extraction, persistence)       │
├─────────────────────────────────────────────────────────────┤
│                     Core Domain Layer                       │
│    (Types, channels, media, scheduling logic)               │
└─────────────────────────────────────────────────────────────┘
```

## Core Domain Layer

### Type Safety

The core layer uses newtypes and enums to ensure type safety at compile time:

```rust
pub struct ChannelId(String);
pub struct MediaId(String);
pub struct BlockId(String);
```

These prevent accidental mixing of different ID types and make the code self-documenting.

### Key Components

1. **Channel** (`channel.rs`)
   - Defines channel configuration
   - Schedule templates (serialized, marathon, movies)
   - Commercial/filler configuration
   - Timing tolerances

2. **Media** (`media.rs`)
   - MediaItem: Individual media file representation
   - MediaMetadata: Extracted metadata (duration, resolution, etc.)
   - MediaPool: Collection of media for specific purposes
   - MediaSource: Filesystem scan configuration

3. **Types** (`types.rs`)
   - Weekday enumeration
   - MediaType classification
   - TimingStrictness levels

4. **Commercial Strategy** (`commercial.rs`)
   - CommercialSelector with pluggable strategies
   - Random, weighted, themed, and sequential selection
   - Deduplication logic

5. **Gap Filling** (`filler.rs`)
   - GapAnalysis for understanding timing differences
   - GapFiller for selecting appropriate fillers
   - BlockFiller for managing entire schedule blocks

## Indexer Layer

### Media Scanning

The indexer discovers and catalogs media files:

1. **Scanner** (`scanner.rs`)
   - WalkDir-based filesystem traversal
   - Pattern matching for file extensions
   - Recursive and non-recursive modes

2. **Metadata Extraction** (`metadata.rs`)
   - FFmpeg/ffprobe integration
   - Duration, codec, resolution extraction
   - Tag reading

3. **Database** (`database.rs`)
   - SQLite persistence with sqlx
   - Async operations
   - Schema versioning

## Schedule Engine Layer

### Schedule Generation

1. **Generator** (`generator.rs`)
   - Creates 24-hour schedules from midnight
   - Handles different channel types
   - Episode progression tracking
   - Channel media source path filtering

2. **Resolver** (`resolver.rs`)
   - Gap detection and analysis
   - Timing adjustment calculations
   - Conflict resolution

3. **Player** (`player.rs`)
   - Playback state management
   - Position tracking
   - Pause/resume handling

4. **Executor** (`executor.rs`)
   - Long-running tokio task, one per server
   - Maintains "now playing" per channel deterministically
   - Broadcasts StateUpdate on block transitions
   - Day-keyed schedule caching (regenerates on date rollover)
   - Foundation for streaming, WebSocket, and native player

## Dioxus Frontend

### Architecture

Single Rust codebase compiling to WASM (web) and native desktop:

- **No dioxus-fullstack** — frontend uses `reqwest` to call REST API
- **CSS via `include_str!`** — styles embedded in binary
- **Client-side routing** — Dioxus router handles all page navigation
- **Cross-platform sleep** — `platform::sleep_secs()` (tokio vs gloo-timers)
- **API base URL** — `web_sys::window().location().origin()` for WASM

### Module Structure

```
src/frontend/
├── mod.rs          # Route enum, App component
├── api.rs          # REST API client (reqwest)
├── platform.rs     # Cross-platform utilities
├── styles.rs       # CSS embedding
└── components/
    ├── layout.rs   # App shell (Header, content, Footer)
    ├── guide.rs    # TV Guide page (PIP + status + grid)
    ├── channel.rs  # Channel viewer page
    ├── player.rs   # VideoPlayer + PipPlayer
    ├── status.rs   # Status panels
    └── ...
```

### Build Targets

- `dx build --platform web --bin whatson-web` — WASM web app
- `cargo run --bin whatson-desktop --features desktop` — native desktop

The desktop binary embeds an Axum server + ScheduleExecutor as background
tokio tasks, then launches the Dioxus desktop window.

### WASM Compatibility

Server-only modules guarded with `#[cfg(not(target_arch = "wasm32"))]`:
- `indexer`, `schedule_engine`, `shared_state`, `utils`, `web`, `player`

## Configuration

Configuration is handled via YAML files with strong typing:

```yaml
channels:
  - id: "anime-classics"
    name: "Anime Classics"
    template:
      serialized:
        block_duration: "30m"
        schedule:
          monday: ["sailor-moon", "dragon-ball"]
```

The config parser uses serde for type-safe deserialization with custom deserializers for duration strings.

## Error Handling

All errors flow through `WhatsOnError`:

```rust
pub enum WhatsOnError {
    Config(String),
    Indexing(String),
    Scheduling(String),
    Database(sqlx::Error),
    Io(std::io::Error),
    FFmpeg(String),
    // ...
}
```

## Async Runtime

The application uses tokio for async operations:
- Database I/O
- File system operations
- Web server and streaming
- Schedule executor

## Testing Strategy

1. **Unit Tests**: Inline `#[cfg(test)]` blocks in key modules (generator, executor, shared_state, core types, streaming, websocket)
2. **Test count**: 36 tests, 0 warnings
3. **Lint enforcement**: `unused_imports = "deny"` in `Cargo.toml`

## Media Streaming

### Codec Detection

At stream time, `probe_transcode_needs()` uses ffprobe to check:
- **Video pixel format**: 10-bit (yuv420p10le) → needs re-encoding
- **Audio codec**: non-AAC/MP3/Opus → needs transcoding

### Stream Modes

- **Copy mode**: 8-bit H.264 + AAC → `-c copy` (fast, no re-encoding)
- **Transcode mode**: 10-bit video → libx264 yuv420p; non-AAC → AAC 192k
- **204 No Content**: returned when media has ended within a block

## Phase Summary

### Phase 2: Player Backend — COMPLETE
- Schedule executor (deterministic "now playing" per channel)
- Web media streaming via ffmpeg (transmux + selective transcode)
- WebSocket state broadcasting with channel subscriptions
- Native player backend: `PlayerBackend` trait + MPV IPC (feature-gated)
- 36 tests, 0 warnings

### Phase 3: Frontend Rewrite (Dioxus) — COMPLETE
- Single Rust codebase for web (WASM) and desktop (native)
- Replaced Askama templates and vanilla JS entirely
- Automatic codec detection and selective transcoding
- Video error retry with graceful fallback

### Phase 4: Extended Features
- EPG data integration
- Dynamic schedule updates
- Commercial configuration
- Frame-accurate stream seeking (re-encode initial GOP)

## Design Principles

1. **Type Safety**: Use strong types everywhere, avoid stringly-typed APIs
2. **Fail Fast**: Validate at boundaries, use Result types
3. **Explicit Dependencies**: No hidden global state
4. **Testability**: Design for testing, use traits for mocking
5. **Performance**: Zero-cost abstractions, efficient data structures
