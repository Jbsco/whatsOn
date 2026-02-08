# whatsOn v2.0

TV Scheduler - Television broadcast station emulator

## Overview

whatsOn is a TV scheduler application that emulates the classic TV guide channel experience. It creates scheduled "channels" from your local media library, filling gaps with commercials and interstitial media that you control and configure. Think of it as having your own private TV station that serves up your favorite shows, configurable to match your schedule.

## Features

- **Multiple Channel Types**: Serialized shows, marathons, and movies with configurable time blocks
- **Smart Scheduling**: Time-based blocks with intelligent gap filling and commercial insertion
- **Commercial Management**: Configurable strategies (random, weighted, themed, sequential)
- **Flexible Configuration**: Any channel type can be used for music, weather, or specialty content via standard templates
- **Cross-Platform**: Built with Rust (tested on Linux; cross-platform in-progress)
- **Modern Architecture**: Async runtime, type-safe domain models, SQLite persistence

## Quick Start

1. **Install dependencies**:
   ```bash
   # macOS
   brew install ffmpeg

   # Ubuntu/Debian
   sudo apt-get install ffmpeg libsqlite3-dev

   # Windows
   # Download from https://ffmpeg.org/download.html
   ```

2. **Build the project**:
   ```bash
   cargo build --release
   ```

3. **Configure channels**:
   Edit `config/channels.yaml` to define your channels.

4. **Index your media**:
   ```bash
   ./target/release/whatson --index-only
   ```

5. **Run the scheduler**:
   ```bash
   ./target/release/whatson
   ```

## Project Status

**Phase 2: Player Backend** — COMPLETE

See [ROADMAP.md](ROADMAP.md) for the full development plan.

### What's Working

- Schedule executor runs all channels deterministically (config + wall clock = current block)
- Web media streaming via ffmpeg transmux (MKV/AVI/etc. → fragmented MP4, no re-encoding)
- WebSocket broadcasts state updates on block transitions
- Demo mode with SMPTE test cards and live program info
- Per-channel `audio_language` / `subtitle_language` config (native player only for now)
- Native player backend: `PlayerBackend` trait + MPV IPC (feature-gated, not yet wired to CLI)

### Up Next (Phase 3)

- Dioxus frontend rewrite (web WASM + native desktop from single Rust codebase)

## Demo Mode

Try whatsOn immediately without any media files or configuration:

```bash
cargo run -- --demo
```

Then open http://localhost:8080 to see 5 demo channels with SMPTE test cards
showing live program info. The schedule executor runs all channels deterministically
— the Channel Guide shows what's playing now across all channels.

## Web Interface

whatsOn includes a built-in web interface for accessing your TV scheduler from any device on your local network. Perfect for NAS deployments!

### Starting the Web Server

```bash
# Start with web server on default port 8080
./target/release/whatson

# Start on a custom port
./target/release/whatson --web-port 3000

# Disable web server
./target/release/whatson --web-port 0
```

### Accessing the Interface

Once running, open your web browser and navigate to:
- **Local**: http://localhost:8080
- **Network**: http://<your-ip>:8080 (e.g., http://192.168.1.100:8080)

### Web Interface Features

- **TV Guide** (`/guide`): Full-viewport grid-style TV guide with proportional schedule blocks, PIP preview, timeline scale toggle (T key: 4h/8h/24h)
- **Channel Viewer** (`/channel/<id>`): Watch individual channels with video streaming (or test card in demo mode)
- **Player** (`/player`): Full-screen player with channel selection and controls
- **Configuration** (`/config`): Web-based configuration management
- **Real-time Updates**: WebSocket with channel subscriptions and exponential backoff reconnect
- **Media Streaming**: `GET /api/stream/:channel_id` — ffmpeg transmux to fragmented MP4 with live offset seeking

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
ExecStart=/opt/whatson/whatson --web-port 8080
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
          monday: ["sailor-moon", "dragon-ball"]
          tuesday: ["neon-genesis-evangelion", "serial-experiments-lain"]
          wednesday: ["cowboy-bebop", "trigun"]
          thursday: ["berserk", "gundam-wing"]
          friday: ["slayers", "tenchi-muyo"]
          saturday: ["ghost-in-shell-ova", "macross-plus"]
          sunday: ["perfect-blue", "memories"]
```

### OVA Collection
Marathon of OVA series:
```yaml
  - id: "ova-marathon"
    name: "OVA Collection"
    template:
      marathon:
        block_duration: "45m"
    media_sources:
      - path: "/media/anime/ovas"
        recursive: true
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

### Music Channel (Animal Crossing Style)
Scheduled music that updates every 30 minutes, with static visuals:
```yaml
  - id: "ac-music"
    name: "AC Music Radio"
    template:
      serialized:
        block_duration: "30m"
        schedule:
          monday:
            - "06:00-gc-1h-loop"
            - "07:00-gc-1h-loop"
            - "08:00-ww-1h-loop"
            # ... continues through the day
          tuesday:
            - "06:00-cf-1h-loop"
            - "07:00-cf-1h-loop"
            # ... continues
    media_sources:
      - path: "/media/music/animal-crossing"
        patterns: ["*.mp3", "*.flac", "*.ogg"]
    # Visual accompaniment could be:
    # - Static image (clock, weather, villagers)
    # - Video file (gameplay loop, weather channel style)
    # - Generated visualizer
```

### Weather Channel (with VCR Classique)
Looping weather clips with background music:
```yaml
  - id: "weather-vibes"
    name: "Weather Channel"
    template:
      marathon:
        block_duration: "15m"
    media_sources:
      - path: "/media/weather-clips"
        patterns: ["*.mp4", "*.mkv"]
    commercials:
      strategy: "sequential"
      pools:
        - path: "/media/music/vcr-classique"
          # Background music plays during weather clips
          # Could also be: smooth-jazz, lofi, ambient, vaporwave
    timing:
      strictness: "relaxed"
      allow_clip: true
```

### Mystery Cult Classics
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
- **Web Interface**: Axum-based server with HTML/CSS/JS frontend
- **Shared State**: Broadcast-based state coordination for all interfaces
- **Schedule Executor**: Deterministic background task tracking current block per channel
- **Native Player**: MPV backend via JSON IPC (feature-gated)
- **Dioxus Frontend** (Phase 3): Web (WASM) + native desktop from single Rust codebase

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for details.

## Development

**Current Phase**: Phase 3 — Dioxus Frontend Rewrite (Phase 2 complete)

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
│   │   ├── mod.rs            # Router and server setup
│   │   ├── api.rs            # REST API endpoints
│   │   ├── handlers.rs       # Page handlers (Askama)
│   │   ├── streaming.rs      # HTTP media streaming
│   │   └── websocket.rs      # WebSocket with broadcast
│   ├── player/               # Native player (feature-gated)
│   │   ├── backend.rs        # PlayerBackend trait
│   │   └── mpv.rs            # MPV IPC implementation
│   ├── shared_state.rs       # Shared state with broadcast
│   ├── demo.rs               # Demo mode with mock data
│   ├── utils/                # Utilities
│   ├── lib.rs                # Library root
│   └── main.rs               # CLI entry point
├── templates/                # Askama HTML templates
├── static/
│   ├── css/style.css         # Dark TV theme, test card styles
│   └── js/                   # JS modules (guide, channel, main)
├── config/                   # Configuration files
├── docs/                     # Documentation
├── .agents/                  # Development planning docs
└── archive/legacy-v1/        # Original C++ implementation
```

### Running Tests

```bash
cargo test                                    # 39 tests
cargo clippy --tests                          # Zero warnings enforced
cargo build --features native-player          # Build with MPV support
cargo clippy --tests --features native-player # Verify feature-gated code
```

### Development Mode

```bash
# Run in demo mode (no config or media needed)
cargo run -- --demo

# Run with debug logging
cargo run -- --log-level debug

# Index media only
cargo run -- --index-only

# Show schedule for channel
cargo run -- --show-schedule anime-classics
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
│   │   ├── sailor-moon/
│   │   └── evangelion/
│   └── ovas/
├── movies/
│   ├── cult/
│   ├── goncharov-1973/
│   └── classics/
├── tv/
│   ├── british/
│   │   ├── it-crowd/
│   │   └── mighty-boosh/
│   └── american/
├── music/
│   ├── animal-crossing/
│   ├── vcr-classique/
│   └── smooth-jazz/
├── commercials/
│   ├── vintage/
│   ├── anime-80s/
│   └── horror-host/
└── weather-clips/
    ├── daytime/
    ├── nighttime/
    └── severe/
```
