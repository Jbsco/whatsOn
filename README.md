# whatsOn v2.0

TV Scheduler - Television broadcast station emulator

## Overview

whatsOn is a TV scheduler application that emulates the classic TV guide channel experience. It creates scheduled "channels" from your local media library, filling gaps with commercials and interstitial media that you control and configure. Think of it as having your own private TV station that serves up your favorite shows, configurable to match your schedule.

## Features

- **Multiple Channel Types**: Serialized shows, marathons, and movies with configurable time blocks (fixed duration or `"auto"` for gap-free playback)
- **Smart Scheduling**: Time-based blocks with intelligent gap filling and commercial insertion
- **Seamless Episode Transitions**: With `block_duration: "auto"`, episodes transition automatically — no dead gaps, no manual intervention
- **Commercial Management**: Configurable strategies (random, weighted, themed, sequential)
- **Flexible Configuration**: Any channel type can be used for music, weather, or specialty content via standard templates. Media sources can be directories or individual file paths.
- **Dioxus Frontend**: Single Rust codebase for web (WASM) and desktop (native) — no JavaScript. Live progress bar with real-time position tracking.
- **Smart Streaming**: Automatic codec detection — transmux for compatible media, transcode only when needed. MSE-based player for universal browser support (including Firefox Android)
- **Cross-Platform**: Built with Rust (tested on Linux; cross-platform in-progress)
- **Modern Architecture**: Async runtime, type-safe domain models, SQLite persistence

## Quick Start

1. **Install dependencies**:
   ```bash
   # macOS
   brew install ffmpeg

   # Ubuntu/Debian
   sudo apt-get install ffmpeg libsqlite3-dev

   # Arch/Manjaro
   sudo pacman -S ffmpeg

   # Also needed for WASM build:
   rustup target add wasm32-unknown-unknown
   cargo install dioxus-cli
   ```

2. **Build the project**:
   ```bash
   cargo build --release
   ```

3. **Build the web frontend** (WASM):
   ```bash
   dx build --platform web --bin whatson-web
   ```

4. **Configure channels**:
   Edit `config/channels.yaml` to define your channels.

5. **Run the scheduler**:
   ```bash
   ./target/release/whatson --config config/channels.yaml
   ```

6. **Open in browser**: http://localhost:3000

## Project Status

**Phase 4: Extended Features** — IN PROGRESS

See [ROADMAP.md](ROADMAP.md) for the full development plan.

### What's Working

- Schedule executor runs all channels deterministically (config + wall clock = current block)
- Auto block duration (`block_duration: "auto"`) for gap-free commercial-free scheduling
- Seamless episode transitions — stream auto-reloads on episode end (both direct and MSE paths)
- Dioxus web app (WASM) with TV guide, channel viewer, and player pages
- Dioxus desktop app with same component tree
- Live progress bar — real-time position and duration tracking in guide and player views
- Web media streaming via ffmpeg with automatic codec detection:
  - **Copy mode**: 8-bit H.264 + AAC/MP3/Opus → fast transmux, no re-encoding
  - **Transcode mode**: 10-bit video → H.264; non-AAC audio → AAC
- MSE (Media Source Extensions) video player for universal browser compatibility
- Mobile browser support (Firefox Android, etc.) via chunked MSE streaming
- Video error retry with "Please stand by" overlay and automatic stream reload
- Individual file paths in `media_sources` (point at specific files, not just directories)
- Graceful shutdown with CancellationToken (no zombie processes)
- Per-channel `audio_language` / `subtitle_language` config (native player only for now)
- Native player backend: `PlayerBackend` trait + MPV IPC (feature-gated)

### Up Next (Phase 4)

- Full 24-hour schedule population (currently generates ~4 hours ahead)
- EPG data import (XMLTV)
- Dynamic schedule updates (config hot-reload)
- Frame-accurate stream seeking

## Web Interface

whatsOn includes a built-in web interface for accessing your TV scheduler from any device on your local network. Perfect for NAS deployments!

### Starting the Server

```bash
# Start with config file (required)
./target/release/whatson --config config/channels.yaml

# Start on a custom port
./target/release/whatson --config config/channels.yaml --web-port 8080
```

### Desktop App

```bash
# Run the native desktop app (also starts web server in background)
cargo run --bin whatson-desktop --features desktop --release -- --config config/channels.yaml --web-port 3000
```

### Accessing the Interface

Once running, open your web browser and navigate to:
- **Local**: http://localhost:3000
- **Network**: http://<your-ip>:3000 (e.g., http://192.168.1.100:3000)

### Web Interface Features

- **TV Guide** (`/guide`): Full-viewport grid-style TV guide with proportional schedule blocks, PIP preview, timeline scale toggle (T key: 4h/8h/24h)
- **Channel Viewer** (`/channel/<id>`): Watch individual channels with video streaming
- **Player** (`/player`): Full-screen player with channel selection and controls
- **Real-time Updates**: WebSocket with channel subscriptions and exponential backoff reconnect
- **Media Streaming**: `GET /api/stream/:channel_id` — ffmpeg transmux/transcode to fragmented MP4 with live offset seeking
- **Diagnostics**: `/test/signal` — fMP4 test pattern; `/test/:channel_id` — video diagnostic page

### NAS Deployment

Deploy on your NAS or media server:

```bash
# Example systemd service for Linux/NAS
[Unit]
Description=whatsOn TV Scheduler
After=network.target

[Service]
Type=simple
User=media
WorkingDirectory=/opt/whatson
ExecStart=/opt/whatson/whatson --config /opt/whatson/config/channels.yaml --web-port 3000
Restart=always

[Install]
WantedBy=multi-user.target
```

**Docker support coming soon!**

### Network Storage

Media can be stored on network drives or external storage:

```yaml
# config/channels.yaml
channels:
  - id: "nas-anime"
    name: "NAS Anime"
    media_sources:
      - path: "/mnt/nas/media/anime"  # Network mount
        recursive: true
      - path: "/media/external/anime"  # External drive
        recursive: true
```

Supported storage:
- Local drives (HDD, SSD, external USB)
- Network mounts (NFS, SMB/CIFS, SSHFS)
- NAS devices (Synology, QNAP, TrueNAS, etc.)
- Cloud storage mounts (rclone, etc.)

## Channel Examples

### Classic Anime (80s)
Serialized channel with classic anime in 30-minute blocks:
```yaml
channels:
  - id: "80s-anime"
    name: "Classic Anime Hour"
    template:
      serialized:
        block_duration: "30m"
        schedule:
          monday: ["urusei-yatsura", "lupin-iii"]
          tuesday: ["ranma-1-2", "maison-ikkoku"]
          wednesday: ["city-hunter", "fist-of-north-star"]
          thursday: ["kimagure-orange-road", "touch"]
          friday: ["bubblegum-crisis", "gunbuster"]
          saturday: ["project-a-ko", "dirty-pair"]
          sunday: ["macross", "patlabor"]
    commercials:
      strategy: "themed"
      pools:
        - path: "/media/commercials/anime-80s"
          tags: ["anime", "vintage", "japanese"]
```

### 90s Anime Block
```yaml
  - id: "90s-anime"
    name: "90s Anime Block"
    template:
      serialized:
        block_duration: "30m"
        schedule:
          monday: ["some-show", "other-show"]
          tuesday: ["neon-genesis-evangelion", "serial-experiments-lain"]
          wednesday: ["cowboy-bebop", "trigun"]
          thursday: ["third-show", "show-sequel"]
          friday: ["slayers", "tenchi-muyo"]
          saturday: ["ghost-in-shell-ova", "macross-plus"]
          sunday: ["perfect-blue", "memories"]
```

### British Comedy
Serialized channel with British comedy series:
```yaml
  - id: "brit-comedy"
    name: "British Comedy Hour"
    template:
      serialized:
        block_duration: "30m"
        schedule:
          monday: ["the-it-crowd", "peep-show"]
          tuesday: ["black-books", "spaced"]
          wednesday: ["garth-marenghi", "look-around-you"]
          thursday: ["mighty-boosh", "nathan-barley"]
          friday: ["brass-eye", "jam"]
          saturday: ["blackadder", "fawlty-towers"]
          sunday: ["monty-python", "the-young-ones"]
```

### Cult Cinema
```yaml
  - id: "cult-movies"
    name: "Cult Cinema"
    template:
      movies:
        min_duration: "85m"
        max_duration: "120m"
    media_sources:
      - path: "/media/movies/cult"
    commercials:
      strategy: "random"
      pools:
        - path: "/media/commercials/horror-host"
        - path: "/media/commercials/drive-in"
```

### Auto Block Duration (Gap-Free)
Marathon with `"auto"` — each block matches the episode's actual duration, no dead gaps:
```yaml
  - id: "example-show"
    name: "Example Show"
    audio_language: "jpn"
    subtitle_language: "eng"
    template:
      marathon:
        block_duration: "auto"
    media_sources:
      - path: "/media/anime/example-show"
        recursive: true
        patterns: ["*.mkv"]
```

### Curated Movie Playlist (Individual Files)
Marathon with specific movies by file path — no directory scanning:
```yaml
  - id: "movie-night"
    name: "Movie Night"
    media_sources:
      - path: "/mnt/movies/Gone in 60 Seconds/movie.mkv"
      - path: "/mnt/movies/The Italian Job/movie.mkv"
      - path: "/mnt/movies/Drive/drive.mkv"
    template:
      marathon:
        block_duration: "auto"
```

### Goncharov (1973)
The legendary lost Scorsese film:
```yaml
  - id: "goncharov-channel"
    name: "Goncharov 24/7"
    template:
      marathon:
        block_duration: "145m"  # Exact runtime of Goncharov
    media_sources:
      - path: "/media/movies/goncharov-1973"
    commercials:
      strategy: "themed"
      pools:
        - path: "/media/commercials/70s-italy"
          tags: ["italian", "gangster", "vintage"]
```

## Configuration

See [docs/CONFIG_REFERENCE.md](docs/CONFIG_REFERENCE.md) for full configuration options.

Basic example:

```yaml
channels:
  - id: "anime-classics"
    name: "Anime Classics"
    template:
      serialized:
        block_duration: "30m"
        schedule:
          monday: ["urusei-yatsura", "lupin-iii"]
          tuesday: ["ranma-1-2", "maison-ikkoku"]
    media_sources:
      - path: "/path/to/anime"
        recursive: true
    commercials:
      strategy: "random"
      pools:
        - path: "/path/to/commercials"
          weight: 1.0
```

## Architecture

This project uses a modular architecture:

- **Core Domain**: Type-safe models for channels, media, and scheduling
- **Indexer**: Media scanning and metadata extraction via FFmpeg
- **Schedule Engine**: Time-based schedule generation and gap resolution
- **Schedule Executor**: Deterministic background task tracking current block per channel
- **Web Server**: Axum-based API + WASM static file serving
- **Streaming**: ffmpeg transmux/transcode with automatic codec detection
- **Shared State**: Broadcast-based state coordination for all interfaces
- **Dioxus Frontend**: Web (WASM) + native desktop from single Rust codebase
- **Native Player**: MPV backend via JSON IPC (feature-gated)

See [.agents/ARCHITECTURE.md](.agents/ARCHITECTURE.md) for details.

## Development

**Current Phase**: Phase 4 — Extended Features (Phases 1-3.5 complete)

### Project Structure

```
whatsOn/
├── src/
│   ├── core/                 # Domain models and logic
│   ├── indexer/              # Media scanning and database
│   ├── schedule_engine/
│   │   ├── generator.rs      # 24-hour schedule generation
│   │   ├── executor.rs       # Real-time schedule execution
│   │   ├── player.rs         # Playback state management
│   │   └── resolver.rs       # Gap resolution
│   ├── web/
│   │   ├── mod.rs            # Router + WASM dist serving
│   │   ├── api.rs            # REST API endpoints
│   │   ├── handlers.rs       # Fallback + diagnostic pages
│   │   ├── streaming.rs      # ffmpeg transmux/transcode + test signal
│   │   └── websocket.rs      # WebSocket with broadcast
│   ├── frontend/
│   │   ├── mod.rs            # Routes, App component
│   │   ├── api.rs            # REST API client (reqwest)
│   │   ├── platform.rs       # Cross-platform utilities
│   │   ├── styles.rs         # CSS embedding
│   │   └── components/       # Dioxus UI components
│   ├── player/               # Native player (feature-gated)
│   │   ├── backend.rs        # PlayerBackend trait
│   │   └── mpv.rs            # MPV IPC implementation
│   ├── bin/
│   │   ├── web.rs            # WASM entry point
│   │   └── desktop.rs        # Desktop entry point
│   ├── shared_state.rs       # Shared state with broadcast
│   ├── utils/                # Utilities
│   ├── lib.rs                # Library root
│   └── main.rs               # Server CLI entry point
├── assets/css/dioxus.css     # Frontend styles
├── Dioxus.toml               # dx CLI config
├── config/                   # Configuration files
├── docs/                     # Documentation
├── .agents/                  # Development planning docs
└── archive/legacy-v1/        # Original C++ implementation
```

### Running Tests

```bash
cargo test                                    # 40 tests
cargo clippy --tests                          # Zero warnings enforced
cargo build --features native-player          # Build with MPV support
cargo clippy --tests --features native-player # Verify feature-gated code
```

### Building the Web App

```bash
# Build WASM frontend (required for web interface)
dx build --platform web --bin whatson-web

# WASM dist output at: target/dx/whatson-web/debug/web/public/
```

### Development Mode

```bash
# Run with config file
cargo run -- --config config/channels.yaml

# Run with debug logging
cargo run -- --config config/channels.yaml --log-level debug

# Run desktop app
cargo run --bin whatson-desktop --features desktop -- --config config/channels.yaml --web-port 3000

# Index media only
cargo run -- --config config/channels.yaml --index-only
```

## License

MIT License - See LICENSE file for details.

## History

This is a complete rewrite of an original C++ implementation (v1.1) from 2022.
The new version features:
- Cross-platform support
- SQLite persistence
- YAML configuration
- Async runtime
- Type-safe domain models
- Dioxus web + desktop frontend

## Media Organization Tips

Organize your media like this for best results:

```
/media/
├── anime/
│   ├── 80s-classics/
│   │   ├── urusei-yatsura/
│   │   ├── lupin-iii/
│   │   └── ranma-1-2/
│   ├── 90s-classics/
│   │   ├── some-show/
│   │   └── evangelion/
│   └── ovas/
├── movies/
│   ├── cult/
│   └── classics/
├── tv/
│   └── british/
│       ├── it-crowd/
│       └── mighty-boosh/
├── commercials/
│   ├── vintage/
│   └── anime-80s/
└── weather-clips/
```
