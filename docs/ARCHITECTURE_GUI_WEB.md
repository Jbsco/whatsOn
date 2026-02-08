# Architecture: Web Interface and Native Desktop Coexistence

## Overview

whatsOn is designed to support multiple user interfaces that observe the same
schedule executor state. This document explains how the web interface
(implemented now), the future Dioxus-based frontend (Phase 3), and native
desktop playback coexist.

The core principle is the **broadcast TV model**: channels are always running.
There is no per-user session. All viewers of a channel see the same content.
Clients tune in and out independently.

## Architecture Diagram

```
+-----------------------------------------------------------------+
|                        User Interfaces                           |
+----------------------------+------------------------------------+
|     Web Interface          |     Dioxus Desktop (Phase 3)       |
|   (Any device/browser)     |     (Native desktop app)           |
|                            |                                    |
|  +--------------------+   |  +------------------------------+  |
|  |   Web Browser      |   |  |     Dioxus Application       |  |
|  |  +--------------+  |   |  |  +----------+ +------------+ |  |
|  |  |  HTML/JS     |  |   |  |  | TV Guide | |   Player   | |  |
|  |  |   Pages      |  |   |  |  |   View   | |   Widget   | |  |
|  |  +--------------+  |   |  |  +----------+ +------------+ |  |
|  +--------+-----------+   |  +---------+--------------------+  |
|           |               |            |                       |
|  +--------v-----------+   |  +---------v--------------------+  |
|  |    Web Server       |   |  |     Dioxus Event Loop        |  |
|  |    (Axum/Tokio)     |   |  |   (Signals + Local State)    |  |
|  +--------+-----------+   |  +---------+--------------------+  |
+-----------+-----------+---+------------+------------------------+
            |                            |
            |     SharedAppState         |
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

### 1. Schedule Executor (`src/schedule_engine/executor.rs` -- Phase 2.3)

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
    pub config: AppConfig,                           // Shared configuration
    pub db: MediaDatabase,                           // Shared database
    pub playback_states: Arc<RwLock<HashMap<...>>>, // Current playback per channel
    pub update_tx: broadcast::Sender<StateUpdate>,  // Broadcast updates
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
- Dioxus desktop subscribes to receive real-time updates via signals
- Executor broadcasts when block transitions occur

### 4. Database as Source of Truth

SQLite database stores:
- Media index (files, metadata, duration)
- Schedule cache
- Configuration state

Both interfaces read from the same database. Playback position is not
persisted -- it is recalculated deterministically by the executor.

## How They Work Together

### Scenario 1: Web Viewer Tunes to a Channel

```
1. User navigates to /channel/80s-anime
2. Web handler queries executor for current block + offset
3. Page renders with schedule info, connects WebSocket
4. Browser requests /api/stream/80s-anime
5. Streaming endpoint serves current file, browser seeks to offset
6. WebSocket subscription receives future block transitions
7. On transition: browser loads new stream URL automatically
```

### Scenario 2: Native Player Receives Command from Executor

```
1. Executor determines block transition on channel 80s-anime
2. Executor sends command to native player: play file X at offset 0
3. Native player opens file directly from disk (no HTTP)
4. Native player reports position back to SharedAppState
5. Web viewers of the same channel see synchronized state
```

### Scenario 3: Multiple Viewers, Different Channels

```
1. Browser A watches /channel/80s-anime via web stream
2. Browser B watches /channel/brit-comedy via web stream
3. Native player watches 90s-anime from disk
4. All three observe different executor channels independently
5. No interaction between them -- broadcast TV model
```

### Scenario 4: Native Player Pause (Local Only)

```
1. User pauses the native player
2. Native player stops rendering locally
3. Executor continues advancing the schedule (channels never stop)
4. Web viewers of the same channel are unaffected
5. When native player resumes, it re-syncs to executor position
```

## Implementation Details

### Web Interface

**Current Implementation:**
- Runs Axum web server
- Uses SharedAppState for all data
- WebSocket at `/ws` for real-time updates
- Serves HTML/CSS/JS to browsers

**Access Pattern:**
```rust
// Web handler
pub async fn channel_view(
    State(state): State<SharedAppState>,
    Path(channel_id): Path<String>,
) -> impl IntoResponse {
    let playback = state.get_playback_state(&channel_id).await;
    // Render template with current state
}
```

### Dioxus Desktop (Phase 3)

**Planned Implementation:**
- Native desktop application via Dioxus desktop renderer
- Same component tree as web WASM target
- Uses SharedAppState directly (same process)
- Signals driven by executor broadcasts
- Embedded video widget for native playback

**Access Pattern:**
```rust
// Dioxus signal driven by executor broadcast
fn ChannelViewer(channel_id: ChannelId) -> Element {
    let now_playing = use_signal(|| None);

    use_effect(move || {
        // Subscribe to executor broadcasts for this channel
        // Update signal on block transitions
    });

    rsx! {
        // Render based on now_playing signal
    }
}
```

## Running Modes

### Web Only (Current)

```bash
./target/release/whatson --web-port 8080
```
- Web interface on port 8080
- Executor runs, schedule advances
- No native player window

### With Native Player (Phase 2.7)

```bash
./target/release/whatson --web-port 8080 --features native-player
```
- Web server on port 8080
- Native MPV player window
- Both observe the same executor

### Dioxus Desktop (Phase 3)

```bash
./target/release/whatson-desktop
```
- Dioxus native window with embedded video
- Web API still available (same process)
- Single binary, no separate server

## Use Cases

### NAS/Media Server Deployment

```
whatsOn runs on NAS (headless)
+-- Web interface: Access from TV, phone, tablet
+-- No native player needed
+-- Family members use web browsers
```

### Desktop Power User

```
whatsOn runs on desktop
+-- Dioxus native app: Primary interface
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
4. **Flexible Deployment**: Web-only, native-only, or both
5. **Future Proof**: New interfaces just subscribe to executor broadcasts

## Future Interface Ideas

With this architecture, additional interfaces could include:

- **Mobile App**: Dioxus mobile target or PWA
- **TV Remote**: Simple IR remote control interface
- **Voice Control**: Alexa/Google Assistant integration
- **API Clients**: Custom scripts using REST API
- **Home Assistant**: Integration with home automation

## Development Guidelines

When adding a new interface:

1. **Observe Executor**: Subscribe to StateUpdate broadcasts
2. **Query State**: Use SharedAppState for current data
3. **No Ownership**: Interfaces observe, they don't own playback
4. **Handle Disconnects**: Subscriptions auto-drop on disconnect
5. **Re-sync on Connect**: Query executor for current position on connect

Example boilerplate:

```rust
pub struct NewInterface {
    state: SharedAppState,
    update_rx: broadcast::Receiver<StateUpdate>,
}

impl NewInterface {
    pub fn new(state: SharedAppState) -> Self {
        let update_rx = state.subscribe();
        Self { state, update_rx }
    }

    pub async fn run(&mut self) {
        loop {
            tokio::select! {
                Ok(update) = self.update_rx.recv() => {
                    self.handle_update(update);
                }
                // Handle user input...
            }
        }
    }
}
```

## Summary

The web interface and Dioxus desktop app are complementary interfaces to the
same broadcast TV system. They share:

- Same schedule executor (single authority on playback)
- Same configuration
- Same media database
- Real-time synchronization via StateUpdate broadcasts
- Independent channel tuning (broadcast TV model)

This design allows users to choose their preferred interface while ensuring a
consistent experience across all devices and platforms.
