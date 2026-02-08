# whatsOn Architecture

## Overview

whatsOn v2.0 is built with a modular, layered architecture designed for reliability, performance, and maintainability. The codebase follows Rust best practices with strong type safety and clear separation of concerns.

## Architecture Layers

```
┌─────────────────────────────────────────────────────────────┐
│                     Client Layer                            │
│  Web (Axum + templates + JS)  |  Native (Dioxus, Phase 3)  │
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
   - FFmpeg/ffprobe integration via ffprobe-rs
   - Duration, codec, resolution extraction
   - Tag reading

3. **Database** (`database.rs`)
   - SQLite persistence with sqlx
   - Async operations
   - Schema versioning

## Schedule Engine Layer

### Schedule Generation

1. **Generator** (`generator.rs`)
   - Creates 24-hour schedules from templates
   - Handles different channel types
   - Episode progression tracking

2. **Resolver** (`resolver.rs`)
   - Gap detection and analysis
   - Timing adjustment calculations
   - Conflict resolution

3. **Player** (`player.rs`)
   - Playback state management
   - Position tracking
   - Pause/resume handling

4. **Executor** (`executor.rs`) — Phase 2.3
   - Long-running tokio task, one per server
   - Maintains "now playing" per channel deterministically
   - Broadcasts StateUpdate on block transitions
   - Foundation for streaming, WebSocket, and native player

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

This provides:
- Clear error categorization
- Proper error propagation
- Context for debugging

## Async Runtime

The application uses tokio for async operations:
- Database I/O
- File system operations
- Future extensibility for network operations

## Testing Strategy

1. **Unit Tests**: Inline `#[cfg(test)]` blocks in key modules (demo, generator, shared_state, core types). Coverage is minimal — most modules lack tests.
2. **Integration Tests**: `tests/` directory exists but is not yet populated
3. **Fixtures**: `tests/fixtures/` directory exists but is not yet populated
4. **Demo Mode**: Serves as an informal integration test (`cargo run -- --demo`)

## Future Extensions

### Phase 2: Player Backend — COMPLETE
- Schedule executor (deterministic "now playing" per channel)
- Web media streaming via ffmpeg transmux (any container → fragmented MP4, `-c copy`)
- WebSocket state broadcasting with channel subscriptions
- Native player backend: `PlayerBackend` trait + MPV IPC implementation
  (feature-gated, not yet wired to executor — groundwork for Phase 3 desktop)
- Per-channel `audio_language` / `subtitle_language` config (native player
  only; web track selection deferred to Phase 4 pending ffprobe integration)
- 39 tests, 0 warnings

### Phase 3: Frontend Rewrite (Dioxus)
- Single Rust codebase for web (WASM) and desktop (native)
- Replaces Askama templates and vanilla JS
- Shared types with backend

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
