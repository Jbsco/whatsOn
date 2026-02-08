# Web Interface Documentation

whatsOn v2.0 includes a built-in web interface that allows you to access and control your TV scheduler from any device with a web browser. This is perfect for NAS deployments and makes it easy to watch your scheduled channels on any device on your local network.

## Overview

The web interface is a Dioxus WASM single-page application (SPA) that provides:
- **TV Guide**: Grid-style guide showing all channels and upcoming programs
- **Channel Viewer**: Individual channel pages with embedded video player
- **Player**: Full-screen player with channel switching
- **Real-time Updates**: Live schedule updates via WebSocket

## Architecture

```
┌─────────────────┐     HTTP/WebSocket      ┌─────────────────┐
│   Web Browser   │◄───────────────────────►│  whatsOn Server │
│  (Dioxus WASM)  │                         │   (Port 3000)   │
└─────────────────┘                         └────────┬────────┘
                                                      │
                        ┌─────────────────────────────┼──────────────┐
                        │                             │              │
                   ┌────▼────┐  ┌──────▼─────┐  ┌────▼─────┐  ┌────▼────┐
                   │  Media  │  │  Schedule  │  │   API    │  │  WASM   │
                   │  Files  │  │   Engine   │  │ Endpoints│  │  Dist   │
                   └─────────┘  └────────────┘  └──────────┘  └─────────┘
```

The Dioxus WASM app is compiled with `dx build --platform web --bin whatson-web`
and served as static files by the Axum server. The frontend uses `reqwest` to
call the REST API for data and `<video>` elements for streaming.

## Starting the Web Server

### With Config File (Required)

```bash
./target/release/whatson --config config/channels.yaml
```

### Custom Port

```bash
./target/release/whatson --config config/channels.yaml --web-port 8080
```

### Desktop App (Also Starts Web Server)

```bash
cargo run --bin whatson-desktop --features desktop -- --config config/channels.yaml --web-port 3000
```

### Development Mode

```bash
# With debug logging
cargo run -- --config config/channels.yaml --log-level debug

# Rebuild WASM after frontend changes
dx build --platform web --bin whatson-web
```

## Accessing the Interface

Once the server is running, access it via:

- **Local**: http://localhost:3000
- **Network**: http://<server-ip>:3000

## Pages

### TV Guide (`/guide`)

Full-viewport TV guide grid displaying:
- All configured channels with proportional schedule blocks
- Current-time indicator overlay
- PIP video preview with mute toggle (upper-left)
- Status panels: clock, channel info, progress bar, system status (upper-right)
- Timeline scale toggle: press `T` to cycle 4h → 8h → 24h
- Click a channel row to preview it in the PIP

### Channel Viewer (`/channel/<channel_id>`)

Individual channel page featuring:
- Full-width video player with autoplay
- "Now Playing" and schedule information
- Error retry with "Please stand by" overlay

Example: `/channel/80s-anime`

### Player (`/player`)

Full-screen player with:
- Large video player
- Channel selector dropdown
- Autoplay on channel selection
- Current program information

### Home (`/`)

Landing page with grid of available channels.

## API Endpoints

The web interface exposes a REST API:

### List Channels
```
GET /api/channels
```

### Get Schedule
```
GET /api/channels/{channel_id}/schedule
```

Returns the full day schedule (from midnight UTC), matching the executor's
schedule generation.

### Get Current Media
```
GET /api/channels/{channel_id}/current
```

Returns what is currently playing, live from the executor.

### Stream Channel Video
```
GET /api/stream/{channel_id}
```

Streams the current media for a channel via ffmpeg. The streaming engine
automatically detects source codecs:

- **Copy mode**: 8-bit H.264 + AAC/MP3/Opus → fast transmux to fMP4
- **Transcode mode**: 10-bit video → re-encode to H.264; non-AAC audio → AAC
- Seeks to the executor's current offset via `-ss`
- Returns 204 No Content when media has ended within a block

**Known limitations**:
- With `-c copy`, seeking snaps to the nearest keyframe (~2-10s depending
  on source encoding). Frame-accurate seeking is planned for Phase 4.
- Always uses the first video and audio track.

### Get Media Info
```
GET /api/media/{media_id}
```

## WebSocket

Real-time updates via WebSocket at `/ws`:

### Connection

```javascript
const ws = new WebSocket('ws://localhost:3000/ws');
```

### Channel Subscriptions

Clients can subscribe to specific channels to filter updates:

```
subscribe:80s-anime     // receive updates for this channel
unsubscribe:80s-anime   // stop receiving updates
```

With no subscriptions, the client receives updates for all channels.
Auto-reconnect with exponential backoff (1s → 30s cap).

### Message Types

- **Time Updates**: Every 30 seconds
- **Channel Updates**: On block transitions (media title, position)
- **Schedule Updates**: When schedule regenerates

## Video Playback

### How It Works

The `VideoPlayer` Dioxus component handles video playback:

1. Loads `/api/stream/{channel_id}` as the video source
2. Autoplay enabled with `document::eval()` for play() call
3. On error (block transition, media end, network issue):
   - Shows "Please stand by" overlay
   - Retries after 5 seconds with cache-busting URL parameter
4. On successful playback: clears error state

### Codec Compatibility

The streaming engine uses ffprobe to detect source codecs at stream time:

| Source | Action | Speed |
|--------|--------|-------|
| 8-bit H.264 + AAC | Copy (transmux) | Fast |
| 8-bit H.264 + FLAC/DTS | Copy video, transcode audio | Medium |
| 10-bit H.264/H.265 + any | Transcode video + audio | Slower |

## NAS Deployment

### Systemd Service (Linux)

Create `/etc/systemd/system/whatson.service`:

```ini
[Unit]
Description=whatsOn TV Scheduler
After=network.target

[Service]
Type=simple
User=media
Group=media
WorkingDirectory=/opt/whatson
ExecStart=/opt/whatson/whatson --config /opt/whatson/config/channels.yaml --web-port 3000
Restart=always
RestartSec=10

[Install]
WantedBy=multi-user.target
```

### Network Storage

Mount network drives before starting:

```yaml
channels:
  - id: "nas-channel"
    name: "NAS Channel"
    media_sources:
      - path: "/mnt/nas/media/movies"
```

## Security Considerations

**Note**: The web interface is designed for local network use only.

- Runs on all interfaces (`0.0.0.0`) by default
- No authentication (designed for trusted networks)
- Use firewall rules to restrict access if needed

## Troubleshooting

### Cannot Access Web Interface

1. Check if server is running:
   ```bash
   curl http://localhost:3000/api/channels
   ```

2. Ensure WASM is built:
   ```bash
   dx build --platform web --bin whatson-web
   ```
   Without the WASM build, the server shows a fallback HTML page.

3. Check port binding:
   ```bash
   ss -tlnp | grep 3000
   ```

### Video Not Playing

1. Check that `ffmpeg` and `ffprobe` are installed and on `$PATH`
2. Check browser console for errors
3. Verify media files are accessible from the server
4. Try different browser (Chrome/Firefox recommended)
5. Check server logs for ffmpeg errors

### "Please Stand By" Won't Clear

This usually means the stream source has an issue:
1. Check that the media file exists and is readable
2. Check server logs for ffmpeg transcode errors
3. The video will automatically retry every 5 seconds

## Browser Compatibility

- **Chrome/Edge**: Full support
- **Firefox**: Full support
- **Safari**: Full support
- **Mobile browsers**: Full support (iOS Safari, Chrome Mobile)

## Development

### Adding New Pages

1. Create component in `src/frontend/components/`
2. Add route variant to `Route` enum in `src/frontend/mod.rs`
3. Add navigation link in header component
4. Update CSS in `assets/css/dioxus.css`

### Rebuilding WASM

After frontend changes:
```bash
dx build --platform web --bin whatson-web
```

WASM dist output: `target/dx/whatson-web/debug/web/public/`

### API Development

1. Add endpoint in `src/web/api.rs`
2. Define request/response types
3. Add to router in `src/web/mod.rs`
4. Add client function in `src/frontend/api.rs`

## Future Features

- [ ] HTTPS support
- [ ] EPG data import
- [ ] Frame-accurate stream seeking (Phase 4)
- [ ] WebSocket-driven real-time updates in Dioxus frontend
