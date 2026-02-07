# Architecture: Web Interface and GUI Coexistence

## Overview

whatsOn v2.0 is designed to support multiple user interfaces that share the same underlying application state. This document explains how the web interface (implemented now) and the future Iced-based GUI (Phase 4) will coexist and interact.

## Architecture Diagram

```
┌─────────────────────────────────────────────────────────────────────┐
│                         User Interfaces                             │
├──────────────────────────┬──────────────────────────────────────────┤
│     Web Interface        │         Iced GUI (Phase 4)               │
│   (Any device/browser)   │      (Native desktop app)                │
│                          │                                          │
│  ┌────────────────────┐  │  ┌──────────────────────────────────┐   │
│  │   Web Browser      │  │  │        Iced Application          │   │
│  │  ┌──────────────┐  │  │  │  ┌──────────┐  ┌──────────────┐  │   │
│  │  │  HTML/JS     │  │  │  │  │ TV Guide │  │   Player     │  │   │
│  │  │   Pages      │  │  │  │  │   View   │  │   Widget     │  │   │
│  │  └──────────────┘  │  │  │  └──────────┘  └──────────────┘  │   │
│  └────────┬───────────┘  │  └──────────┬───────────────────────┘   │
│           │              │             │                           │
│  ┌────────▼───────────┐  │  ┌──────────▼───────────────────────┐   │
│  │    Web Server      │  │  │      GUI Event Loop              │   │
│  │    (Axum/Tokio)    │  │  │   (Iced + Local State)           │   │
│  └────────┬───────────┘  │  └──────────┬───────────────────────┘   │
└───────────┼──────────────┴─────────────┼───────────────────────────┘
            │                            │
            │      Shared State API      │
            │                            │
┌───────────▼────────────────────────────▼───────────────────────────┐
│                      SharedAppState                                │
│  ┌──────────────────┐  ┌──────────────────┐  ┌──────────────────┐  │
│  │   Config         │  │  Playback States │  │  Broadcast Tx    │  │
│  │   (AppConfig)    │  │  (Channel State) │  │   (Updates)      │  │
│  └──────────────────┘  └──────────────────┘  └──────────────────┘  │
│                                                                    │
│  ┌──────────────────────────────────────────────────────────────┐  │
│  │                    MediaDatabase (SQLite)                     │  │
│  └──────────────────────────────────────────────────────────────┘  │
└────────────────────────────────────────────────────────────────────┘
            │
    ┌───────┴───────┐
    │               │
┌───▼────┐     ┌────▼────┐
│ FFmpeg │     │  Media  │
│/ffprobe│     │  Files  │
└────────┘     └─────────┘
```

## Key Components

### 1. SharedAppState (`src/shared_state.rs`)

The central hub that both interfaces use:

```rust
pub struct SharedAppState {
    pub config: AppConfig,                           // Shared configuration
    pub db: MediaDatabase,                           // Shared database
    pub playback_states: Arc<RwLock<HashMap<...>>>, // Current playback per channel
    pub update_tx: broadcast::Sender<StateUpdate>,  // Broadcast updates
}
```

**Why this design?**
- Both interfaces see the same data simultaneously
- Changes from one interface appear instantly in the other
- No data duplication or synchronization issues
- Thread-safe for concurrent access

### 2. State Updates (`StateUpdate` enum)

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
- GUI subscribes to receive real-time updates
- Schedule engine broadcasts when things change

### 3. Database as Source of Truth

SQLite database stores:
- Media index (files, metadata, duration)
- Playback positions (resume points)
- Schedule cache

Both interfaces read from and write to the same database.

## How They Work Together

### Scenario 1: Start Playing in Web, Control in GUI

```
1. User clicks "Play" on web interface (/channel/80s-anime)
2. Web handler calls SharedScheduleEngine::start_playback()
3. StateUpdate::PlaybackStarted broadcast
4. GUI receives update via subscription
5. GUI updates its player widget to show same content
6. Both show synchronized playback
```

### Scenario 2: Pause in GUI, See in Web

```
1. User clicks "Pause" in Iced GUI
2. GUI calls SharedScheduleEngine::pause_playback()
3. StateUpdate::PlaybackPaused broadcast
4. Web UI receives WebSocket message
5. Web player pauses automatically
6. Status indicator updates on both
```

### Scenario 3: Channel Changes

```
1. User switches to different channel in TV Guide
2. Web requests new schedule from API
3. Schedule engine generates new blocks
4. StateUpdate::ScheduleUpdated broadcast
5. GUI updates its guide view
6. Both show new schedule simultaneously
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

### Iced GUI (Future)

**Planned Implementation:**
- Native desktop application
- Uses same SharedAppState
- Subscribes to updates via async channel
- Renders native widgets (no web view)

**Access Pattern:**
```rust
// GUI update loop
fn update(&mut self, message: Message) {
    match message {
        Message::StateUpdate(update) => {
            match update {
                StateUpdate::PlaybackStarted { channel_id, block } => {
                    self.current_channel = channel_id;
                    self.player.load(block);
                }
                // ... handle other updates
            }
        }
    }
}
```

## Running Both Interfaces

### Option 1: Web Only (Current)

```bash
./target/release/whatson --web-port 8080
```
- Web interface on port 8080
- No GUI window
- Access from any device

### Option 2: Web Disabled (Future — for GUI only)

```bash
./target/release/whatson --web-port 0
```
- No web server
- (Future) Native GUI window opens
- Currently this just runs headless with no UI

### Option 3: Both Interfaces (Future)

> **Note**: The `--gui` flag does not exist yet. This is the planned design for Phase 4.

```bash
./target/release/whatson --web-port 8080 --gui
```
- Web server on port 8080
- GUI window opens
- Use whichever is convenient
- Both stay synchronized

## Shared Components

### Schedule Engine

Both interfaces use the same `SharedScheduleEngine`:

```rust
pub struct SharedScheduleEngine {
    state: SharedAppState,
}

impl SharedScheduleEngine {
    pub async fn start_playback(&self, channel_id: &str, block: ScheduleBlock);
    pub async fn update_position(&self, channel_id: &str, position: Duration);
    pub async fn pause_playback(&self, channel_id: &str);
    pub async fn resume_playback(&self, channel_id: &str);
}
```

### Player Backend

Future player backends (VLC, GStreamer) will:
- Accept commands from both interfaces
- Report position updates to SharedAppState
- Continue playing even if interfaces disconnect

## Use Cases

### NAS/Media Server Deployment

```
whatsOn runs on NAS (headless)
├─ Web interface: Access from TV, phone, tablet
├─ No GUI needed
└─ Family members use web browsers
```

### Desktop Power User

```
whatsOn runs on desktop
├─ GUI: Primary interface while working
├─ Web: Quick check from phone
└─ Both stay in sync
```

### Multi-Room Setup

```
whatsOn runs on main server
├─ Web on TV in living room
├─ GUI on office computer
├─ Web on tablet in kitchen
└─ All show same channels
```

## Technical Benefits

1. **Single Source of Truth**: Database ensures consistency
2. **No State Duplication**: SharedAppState prevents sync issues
3. **Real-time Updates**: Broadcast system keeps everything current
4. **Flexible Deployment**: Use whichever interface fits the situation
5. **Future Proof**: New interfaces just need to implement state access

## Future Interface Ideas

With this architecture, additional interfaces could include:

- **Mobile App**: React Native/Flutter connecting to web API
- **TV Remote**: Simple IR remote control interface
- **Voice Control**: Alexa/Google Assistant integration
- **API Clients**: Custom scripts using REST API
- **Home Assistant**: Integration with home automation

## Development Guidelines

When adding a new interface:

1. **Access State**: Use `SharedAppState::new()` or receive via constructor
2. **Subscribe to Updates**: Call `state.subscribe()` for real-time events
3. **Broadcast Changes**: Use `state.broadcast()` when user changes something
4. **Read from Database**: Use `state.db` for persistent data
5. **Handle Disconnects**: Subscriptions auto-drop on disconnect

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

The web interface and Iced GUI are not competitors but complementary interfaces to the same system. They share:

- ✅ Same configuration
- ✅ Same media database
- ✅ Same playback states
- ✅ Same schedule engine
- ✅ Real-time synchronization

This design allows users to choose their preferred interface while ensuring a consistent experience across all devices and platforms.
