# Web Interface Documentation

whatsOn v2.0 includes a built-in web interface that allows you to access and control your TV scheduler from any device with a web browser. This is perfect for NAS deployments and makes it easy to watch your scheduled channels on any device on your local network.

## Overview

The web interface provides:
- **TV Guide**: Grid-style guide showing all channels and upcoming programs
- **Channel Viewer**: Individual channel pages with embedded video player
- **Player**: Full-screen player with channel switching
- **Configuration**: Web-based config management
- **Real-time Updates**: Live schedule updates via WebSocket

## Architecture

```
┌─────────────────┐     HTTP/WebSocket      ┌─────────────────┐
│   Web Browser   │◄───────────────────────►│  whatsOn Server │
│  (Any Device)   │                         │   (Port 3000)   │
└─────────────────┘                         └────────┬────────┘
                                                      │
                        ┌─────────────────────────────┼──────────────┐
                        │                             │              │
                   ┌────▼────┐  ┌──────▼─────┐  ┌────▼─────┐  ┌────▼────┐
                   │  Media  │  │  Schedule  │  │   API    │  │  Static │
                   │  Files  │  │   Engine   │  │ Endpoints│  │  Files  │
                   └─────────┘  └────────────┘  └──────────┘  └─────────┘
```

## Starting the Web Server

### Default Port (3000)

```bash
./target/release/whatson
```

### Custom Port

```bash
./target/release/whatson --web-port 3000
```

### Disable Web Server

```bash
./target/release/whatson --web-port 0
```

### Development Mode

```bash
# With debug logging
cargo run -- --web-port 3000 --log-level debug
```

## Accessing the Interface

Once the server is running, access it via:

- **Local**: http://localhost:3000
- **Network**: http://<server-ip>:3000

To find your server's IP address:

```bash
# Linux/macOS
ifconfig
ip addr

# Windows
ipconfig
```

## Pages

### Home (`/`)

The landing page showing:
- Welcome message
- Grid of available channels
- Quick action buttons

### TV Guide (`/guide`)

Classic TV guide grid displaying:
- All configured channels
- Time slots (default 4-hour view; press `T` to cycle 4h → 8h → 24h)
- Proportional schedule blocks with current-time indicator
- PIP video frame and status panels in upper section
- Click a channel to select it and see info in the status panel

The guide auto-refreshes every 60 seconds to show current programming.

### Channel Viewer (`/channel/<channel_id>`)

Individual channel page featuring:
- Embedded video player
- "Now Playing" information
- "Up Next" schedule list
- Channel branding

Example: `/channel/80s-anime`

### Player (`/player`)

Full-featured player with:
- Large video player
- Channel selector dropdown
- Play/Pause/Stop controls
- Current program information
- System status (time, playback status)

Best for fullscreen viewing.

### Configuration (`/config`)

Web-based configuration management:
- View channel list
- Edit channel settings (coming soon)
- Manage media sources
- Application settings
- Reindex media library
- Import/export configuration

## API Endpoints

The web interface exposes a REST API:

### List Channels
```
GET /api/channels
```

Response:
```json
{
  "channels": [
    {
      "id": "80s-anime",
      "name": "Classic Anime Hour",
      "schedule_type": "Serialized",
      "block_duration": 30
    }
  ]
}
```

### Get Schedule
```
GET /api/channels/{channel_id}/schedule
```

Response:
```json
{
  "channel_id": "80s-anime",
  "channel_name": "Classic Anime Hour",
  "blocks": [
    {
      "id": "uuid",
      "start_time": "2024-01-01T12:00:00Z",
      "end_time": "2024-01-01T12:30:00Z",
      "duration_minutes": 30,
      "media_title": "Urusei Yatsura",
      "media_duration": 24
    }
  ]
}
```

### Get Current Media
```
GET /api/channels/{channel_id}/current
```

### Stream Channel Video
```
GET /api/stream/{channel_id}
```

Streams the current media for a channel via ffmpeg transmux. The source
file (MKV, AVI, etc.) is remuxed to fragmented MP4 on the fly using
`-c copy` (no re-encoding). Seeks to the executor's current offset via
`-ss` so clients receive the live position immediately.

Returns 404 in demo mode (no real files to stream).

**Known limitations**:
- With `-c copy`, seeking snaps to the nearest keyframe (~2-10s depending
  on source encoding). Frame-accurate seeking is planned for Phase 4.
- Always uses the first audio track. Per-channel `audio_language` and
  `subtitle_language` config is available but only used by the native MPV
  player. Web track selection requires ffprobe integration (Phase 4).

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

### Messages

**Time Updates** (every 30 seconds):
```json
{
  "type": "time_update",
  "timestamp": "2024-01-01T12:00:00Z"
}
```

**Channel Updates** (on block transitions):
```json
{
  "type": "channel_update",
  "channel_id": "80s-anime",
  "media_title": "Urusei Yatsura",
  "position": 120
}
```

**Schedule Updates** (when schedule regenerates):
```json
{
  "type": "schedule_update",
  "channel_id": "80s-anime",
  "blocks": [...]
}
```

### Channel Subscriptions

Clients can subscribe to specific channels to filter updates:

```javascript
ws.send('subscribe:80s-anime');    // receive updates for this channel
ws.send('unsubscribe:80s-anime');  // stop receiving updates
```

With no subscriptions, the client receives updates for all channels.
The client auto-reconnects with exponential backoff (1s → 30s cap).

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
ExecStart=/opt/whatson/whatson --web-port 3000
Restart=always
RestartSec=10

[Install]
WantedBy=multi-user.target
```

Enable and start:

```bash
sudo systemctl enable whatson
sudo systemctl start whatson
sudo systemctl status whatson
```

### Docker (Coming Soon)

```dockerfile
FROM rust:latest as builder
WORKDIR /app
COPY . .
RUN cargo build --release

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y ffmpeg libsqlite3-0
COPY --from=builder /app/target/release/whatson /usr/local/bin/
COPY config/ /config/
EXPOSE 3000
CMD ["whatson", "--web-port", "3000"]
```

### Synology NAS

1. Install FFmpeg package from Package Center
2. Upload `whatson` binary to `/usr/local/bin/`
3. Create config in `/var/packages/whatson/config/`
4. Set up Task Scheduler to run on boot

### Network Storage

Mount network drives before starting:

```bash
# NFS
sudo mount -t nfs nas:/volume1/media /mnt/nas

# SMB/CIFS
sudo mount -t cifs //nas/media /mnt/nas -o username=user

# Add to /etc/fstab for persistence
```

Update config:

```yaml
channels:
  - id: "nas-channel"
    name: "NAS Channel"
    media_sources:
      - path: "/mnt/nas/media/movies"
```
## Security Considerations

**Note**: The web interface is designed for local network use only.

### Network Security
- Runs on all interfaces (`0.0.0.0`) by default
- No authentication (designed for trusted networks)
- Use firewall rules to restrict access if needed

### Recommended Setup
```bash
# Restrict to local network only (example with ufw)
sudo ufw allow from 192.168.1.0/24 to any port 3000

# Or use SSH tunnel for remote access
ssh -L 3000:localhost:3000 user@nas
```

### Future Security Features
- Optional password protection
- HTTPS support
- API tokens
- IP whitelist

## Troubleshooting

### Cannot Access Web Interface

1. Check if server is running:
   ```bash
   curl http://localhost:3000/api/channels
   ```

2. Check firewall:
   ```bash
   sudo ufw status
   sudo iptables -L | grep 3000
   ```

3. Check port binding:
   ```bash
   netstat -tlnp | grep 3000
   ```

### Video Not Playing

1. Check that `ffmpeg` is installed and on `$PATH` (required for streaming)
2. Check browser console for errors
3. Verify media files are accessible from the server
4. Try different browser (Chrome/Firefox recommended)

### Slow Performance

1. Check database size: `ls -lh *.db`
2. Reindex media: `--index-only`
3. Check system resources: `htop`

### WebSocket Not Connecting

1. Check browser console
2. Verify no proxy/firewall blocking WebSocket
3. Try refreshing page

## Browser Compatibility

- **Chrome/Edge**: Full support
- **Firefox**: Full support
- **Safari**: Full support
- **Mobile browsers**: Full support (iOS Safari, Chrome Mobile)

## Performance Tips

1. **Use SSD**: For database and temporary files
2. **Enable Caching**: Static files are cached automatically
3. **Limit Channels**: More channels = more memory usage
4. **Database Maintenance**: Periodically reindex media
5. **Network**: Use wired connection for NAS deployments

## Development

### Adding New Pages

1. Create template in `templates/`
2. Add handler in `src/web/handlers.rs`
3. Add route in `src/web/mod.rs`
4. Add CSS/JS in `static/`

### API Development

1. Add endpoint in `src/web/api.rs`
2. Define request/response types
3. Add to router in `src/web/mod.rs`
4. Update documentation

## Future Features

- [ ] HTTPS support
- [ ] EPG data import
- [ ] Frame-accurate stream seeking (Phase 4)
