# Architecture: Web Interface and Native Desktop Coexistence

## Overview

whatsOn supports multiple user interfaces that observe the same schedule
executor state. The Dioxus frontend provides both web (WASM) and desktop
(native) from a single Rust codebase.

The core principle is the **broadcast TV model**: channels are always running.
There is no per-user session. All viewers of a channel see the same content.
Clients tune in and out independently.

## Architecture Diagram

```
+-----------------------------------------------------------------+
|                        User Interfaces                           |
+----------------------------+------------------------------------+
|     Dioxus Web (WASM)      |     Dioxus Desktop (Native)        |
|   (Any device/browser)     |     (Native desktop app)           |
|                            |                                    |
|  +--------------------+   |  +------------------------------+  |
|  |   Web Browser      |   |  |     Dioxus Application       |  |
|  |  +--------------+  |   |  |  +----------+ +------------+ |  |
|  |  | Dioxus WASM  |  |   |  |  | TV Guide | |   Player   | |  |
|  |  |  Components  |  |   |  |  |   View   | |   Widget   | |  |
|  |  +--------------+  |   |  |  +----------+ +------------+ |  |
|  +--------+-----------+   |  +---------+--------------------+  |
|           |               |            |                       |
|  +--------v-----------+   |  +---------v--------------------+  |
|  | reqwest HTTP client |   |  | reqwest HTTP client          |  |
|  | (→ same-origin API) |   |  | (→ localhost:3000 API)       |  |
|  +--------+-----------+   |  +---------+--------------------+  |
+-----------+-----------+---+------------+------------------------+
            |                            |
            |   Axum REST API + Stream   |
            |                            |
+-----------v----------------------------v------------------------+
|                      Schedule Executor                          |
|  Deterministic: config + wall clock = current block + offset    |
|  Broadcasts StateUpdate on block transitions                    |
+----+---------------------------+--------------------------------+
     |                           |
+----v--------+           +-----v------+
|  Media DB   |           |   Media    |
|  (SQLite)   |           |   Files    |
+-------------+           +------------+
```

## Key Components

### 1. Schedule Executor (`src/schedule_engine/executor.rs`)

The executor is the single authority on "what is playing now." It runs as a
long-lived tokio task and maintains per-channel state deterministically.

All other components observe the executor:
- Web streaming reads the executor to know which file and offset to serve
- WebSocket broadcasts executor state transitions to connected clients
- Native player receives commands from the executor

The executor does not depend on any client being connected. Channels run
whether or not anyone is watching.

### 2. SharedAppState (`src/shared_state.rs`)

The central hub that all interfaces use:

```rust
pub struct SharedAppState {
    pub config: AppConfig,
    pub db: MediaDatabase,
    pub playback_states: Arc<RwLock<HashMap<...>>>,
    pub update_tx: broadcast::Sender<StateUpdate>,
}
```

**Why this design?**
- All interfaces see the same data simultaneously
- Changes from the executor propagate to all observers
- No data duplication or synchronization issues
- Thread-safe for concurrent access

### 3. State Updates (`StateUpdate` enum)

Events broadcast when state changes:

```rust
pub enum StateUpdate {
    PlaybackStarted { channel_id, block },
    PositionUpdated { channel_id, position },
    PlaybackPaused { channel_id },
    PlaybackResumed { channel_id },
    ScheduleUpdated { channel_id },
    MediaIndexed { count },
}
```

**Usage:**
- Web interface uses WebSocket to push updates to browsers
- Dioxus desktop subscribes to receive real-time updates
- Executor broadcasts when block transitions occur

### 4. Database as Source of Truth

SQLite database stores:
- Media index (files, metadata, duration)
- Schedule cache
- Configuration state

Both interfaces read from the same database. Playback position is not
persisted — it is recalculated deterministically by the executor.

## How They Work Together

### Scenario 1: Web Viewer Tunes to a Channel

```
1. User navigates to /channel/80s-anime (Dioxus router)
2. Dioxus component fetches schedule via reqwest → /api/channels/80s-anime/schedule
3. VideoPlayer component loads /api/stream/80s-anime
4. ffmpeg probes codecs, transmux or transcode as needed
5. Browser plays fragmented MP4 stream with autoplay
6. On error (block transition, media end): "Please stand by" → retry after 5s
```

### Scenario 2: Desktop App Launches

```
1. Desktop binary starts Axum server + ScheduleExecutor in background
2. Dioxus desktop window renders same component tree as WASM
3. Components call REST API via reqwest → localhost:3000
4. Video plays via same /api/stream/:channel_id endpoint
5. Web browsers can also connect to the same server simultaneously
```

### Scenario 3: Multiple Viewers, Different Channels

```
1. Browser A watches /channel/80s-anime via web stream
2. Browser B watches /channel/brit-comedy via web stream
3. Desktop app watches 90s-anime
4. All three observe different executor channels independently
5. No interaction between them — broadcast TV model
```

## Running Modes

### Server (Headless)

```bash
./target/release/whatson --config config/channels.yaml --web-port 3000
```
- Web interface on port 3000 (Dioxus WASM app)
- Executor runs, schedule advances
- Access from any browser on the network

### Desktop App

```bash
cargo run --bin whatson-desktop --features desktop -- --config config/channels.yaml --web-port 3000
```
- Dioxus native window with embedded video
- Background Axum server + executor
- Web browsers can also connect

## Use Cases

### NAS/Media Server Deployment

```
whatsOn runs on NAS (headless)
+-- Dioxus WASM app: Access from TV, phone, tablet
+-- No native player needed
+-- Family members use web browsers
```

### Desktop Power User

```
whatsOn runs on desktop
+-- Dioxus desktop app: Primary interface
+-- Web: Quick check from phone
+-- Both observe same executor
```

### Multi-Room Setup

```
whatsOn runs on main server
+-- Web on TV in living room
+-- Web on tablet in kitchen
+-- Dioxus desktop in office
+-- All show same channels, independently tuned
```

## Technical Benefits

1. **Deterministic Schedule**: No state file needed, config + time = position
2. **No State Duplication**: Executor is single authority
3. **Real-time Updates**: Broadcast system keeps observers current
4. **Flexible Deployment**: Web-only, desktop, or both
5. **Single Codebase**: Same Dioxus components for WASM and native
6. **Smart Streaming**: Automatic codec detection, transcode only when needed

## Development Guidelines

When adding a new interface:

1. **Observe Executor**: Subscribe to StateUpdate broadcasts
2. **Query State**: Use SharedAppState for current data
3. **No Ownership**: Interfaces observe, they don't own playback
4. **Handle Disconnects**: Subscriptions auto-drop on disconnect
5. **Re-sync on Connect**: Query executor for current position on connect

## Summary

The web (WASM) and desktop interfaces are the same Dioxus component tree
compiled to different targets. They share:

- Same schedule executor (single authority on playback)
- Same REST API (reqwest client)
- Same configuration
- Same media database
- Independent channel tuning (broadcast TV model)

This design allows users to choose their preferred deployment while ensuring
a consistent experience across all devices and platforms.
