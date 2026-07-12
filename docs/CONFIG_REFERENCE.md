# Configuration Reference

whatsOn uses YAML configuration files for all settings. The main configuration file is `config/channels.yaml`.

## File Structure

```yaml
channels:      # Array of channel definitions
app:           # Application settings (optional)
media_paths:   # Global media paths (optional)
```

## Channel Configuration

Each channel requires:

```yaml
channels:
  - id: "unique-channel-id"     # Required: URL-safe identifier
    name: "Display Name"        # Required: Human-readable name
    template:                   # Required: Schedule template
    media_sources:              # Required: Where to find media
    audio_language: "jpn"       # Optional: Preferred audio language (ISO 639-2/3)
    subtitle_language: "eng"    # Optional: Burn-in subtitle language (ISO 639-2/3)
    transcode_resolution: "720p" # Optional: Max height when transcoding (1080p/720p/480p...)
    commercials:                # Optional: Commercial configuration (parsed, not yet applied)
    timing:                     # Optional: Timing settings
```

Unknown keys anywhere in the file are rejected with an error naming the
field — a misspelled key is never silently ignored. YAML forbids tab
characters for indentation; parse errors list the offending lines when the
file contains tabs.

### Schedule Templates

#### Serialized (Regular TV Schedule)

Different shows each day in fixed time blocks:

```yaml
template:
  type: serialized
  block_duration: "30m"       # Duration string: s, m, h, d — or "auto"
  schedule_start: "07:00"     # Optional: broadcast-day anchor (see below)
  schedule:
    monday: ["show1", "show2"]
    tuesday: ["show3", "show4"]
    wednesday: ["show5", "show6"]
    thursday: ["show7", "show8"]
    friday: ["show9", "show10"]
    saturday: ["weekend-special"]
    sunday: ["weekend-special"]
```

**Show name matching**: schedule entries are slugs matched against your
library's directory and file names, normalized on both sides (lowercase,
runs of non-alphanumerics collapse to hyphens) — `sailor-moon` matches a
`Sailor Moon/` directory. Exact name matches beat prefix matches beat
substring matches, so `gundam` selects a `Gundam/` directory over
`Gundam Wing/` when both exist; use a more specific slug (`gundam-wing`)
to target the latter.

**Episode progression**: every scheduled airing of a show advances one
episode (path order), across the day and across weeks — computed from
config + date alone, so a server restart never loses the position. When a
show runs out of episodes it wraps to the first.

**Slot wrapping**: with fixed `block_duration`, slot 0 is the anchor
(midnight, or `schedule_start` when set) and the day has
`24h / block_duration` slots. A day list shorter than that wraps back to
its start — a 36-entry list at 30m covers 18 hours, then replays from the
first entry. `--check-config` reports per-day slot coverage.

**Broadcast-day anchor** (`schedule_start`): interprets the schedule on
the server's local wall clock with slot 0 at the given time (`"HH:MM"`).
Hours before the anchor belong to the *previous* day's lineup — e.g. with
`schedule_start: "07:00"`, Monday 03:00 is still Sunday's overnight
programming, and Monday's list begins at 07:00. Without it, days start at
UTC midnight.

**Unresolvable entries**: a slug that matches nothing in the channel's
sources logs a warning and leaves that slot empty ("please stand by")
instead of taking the channel down; a schedule where nothing resolves is
an error.

#### Marathon (Sequential Episodes)

Same show with sequential episode progression:

```yaml
template:
  type: marathon
  block_duration: "30m"       # or "auto" for gap-free back-to-back playback
```

Episodes rotate in path order and continue across days — midnight does not
reset the sequence. `block_duration: "auto"` sizes every block to its
episode's actual length: no dead air, no commercials needed.

#### Movies (Variable Length)

Movies and specials with flexible timing:

```yaml
template:
  type: movies
  min_duration: "90m"
  max_duration: "150m"
```

Candidates within the duration range rotate by slot and day, so the same
movie doesn't play at the same time every day.

## Specialized Channel Types

### Music Channels

Music channels play audio files with visual accompaniment. There are several approaches:

#### Animal Crossing Style (Scheduled Music)

Updates every 30 minutes with different hourly themes:

```yaml
channels:
  - id: "ac-music"
    name: "AC Music Radio"
    template:
      type: serialized
      block_duration: "30m"
      schedule:
        monday:
          - "gc-06am"    # GameCube 6am theme
          - "gc-07am"    # GameCube 7am theme
          - "gc-08am"    # GameCube 8am theme
          # ... 48 entries for 24 hours
        tuesday:
          - "ww-06am"    # Wild World 6am theme
          # ... continues
    media_sources:
      - path: "/media/music/animal-crossing"
        patterns: ["*.mp3", "*.flac", "*.ogg"]
    commercials:
      strategy: "random"
      pools:
        - path: "/media/interstitials/ac-kk-slider"
      trimming:
        enabled: true
        max_trim: "5s"      # Precise timing for seamless loops
```

**Visual Accompaniment Options** (configured separately):

1. **Static Image**: Clock display, weather info, game screenshots
2. **Video Loop**: Pre-rendered video with music (e.g., game footage)
3. **Visualizer**: Audio-reactive visualizations (coming in Phase 4)
4. **Scheduled Video**: Different video per time slot

Example visual configuration:
```yaml
# (Future feature - visual accompaniment)
visual_accompaniment:
  type: "static_image"
  path: "/media/images/ac-clock.png"
  # or
  type: "video_loop"
  path: "/media/videos/ac-gameplay-loop.mp4"
```

#### Smooth Jazz / Weather Channel Music

Continuous background music with interstitials:

```yaml
channels:
  - id: "smooth-jazz"
    name: "Smooth Jazz FM"
    template:
      type: marathon
      block_duration: "20m"
    media_sources:
      - path: "/media/music/smooth-jazz"
        patterns: ["*.mp3", "*.flac"]
    commercials:
      strategy: "sequential"
      pools:
        - path: "/media/interstitials/weather-updates"
          # Brief weather announcements every 20 min
```

### Weather Channel Style

Looping weather visuals with background music:

```yaml
channels:
  - id: "weather-vibes"
    name: "Weather Channel"
    template:
      type: marathon
      block_duration: "15m"
    media_sources:
      - path: "/media/weather-clips"
        patterns: ["*.mp4", "*.mkv"]
    commercials:
      strategy: "sequential"
      pools:
        - path: "/media/music/vcr-classique"
          # Background music plays continuously
          # Weather clips loop over the music
        - path: "/media/commercials/local-weather"
          # Actual weather data interstitials
      trimming:
        enabled: true
        max_trim: "10s"
    timing:
      strictness: "relaxed"
      allow_clip: true
```

**Weather Channel Elements**:
- Background music: VCR Classique, smooth jazz, ambient, vaporwave
- Weather clips: Local forecasts, radar loops, international weather
- Interstitials: "Local on the 8s" style updates
- Visuals: Could include cityscapes, nature scenes, or generated graphics

### Audio-Only Channels with Static Visuals

For channels that are primarily audio (podcasts, radio dramas, etc.):

```yaml
channels:
  - id: "podcast-radio"
    name: "Podcast Radio"
    template:
      type: marathon
      block_duration: "60m"
    media_sources:
      - path: "/media/podcasts"
        patterns: ["*.mp3", "*.m4a"]
    # Visual accompaniment would be configured as:
    # - Static show logo
    # - Episode artwork
    # - Generated waveform visualizer
```

### Audio and Subtitle Language

Per-channel audio and subtitle track preferences. Uses ISO 639-2/3
language codes (e.g., `jpn`, `eng`, `fre`, `ger`).

```yaml
channels:
  - id: "anime-jp"
    name: "Anime (Japanese)"
    audio_language: "jpn"       # Select Japanese audio track
    subtitle_language: "eng"    # Select English subtitle track
    # ...
```

**Default behavior** (no fields set): first audio track, no subtitles.

Gracefully ignored if the media lacks the specified track — e.g., AVI
files with hardcoded subtitles, or files with only one audio track.

**Web streaming**: the matching audio track is selected, and subtitles are
burned into the video. Text subs (ASS/SRT) render fully via libass —
styling, positioning, fonts; among multiple matching tracks, "Full"/
"Dialogue" titles are preferred over "Signs"/"Songs". Bitmap subs
(PGS/VobSub) are overlaid. Subtitle burn-in forces video transcoding:
VAAPI hardware encoding is used when a render node exists (with a limited
number of concurrent sessions), falling back to CPU x264. The native MPV
player selects tracks directly without transcoding.

### Media Sources

```yaml
media_sources:
  - path: "/path/to/media"      # Required: Root directory
    recursive: true             # Optional: Scan subdirectories (default: true)
    patterns:                   # Optional: File patterns to match
      - "*.mp4"
      - "*.mkv"
      - "*.avi"
      - "*.mp3"                # For music channels
      - "*.flac"               # Lossless audio
      - "*.ogg"                # Ogg Vorbis
```

### Commercial Configuration

> **Status: parsed but not yet applied.** Commercial insertion is not
> wired into the schedule executor yet — pools configured here validate
> and are ignored at playback. On fixed-duration channels, episodes
> shorter than the block leave dead air until this lands; use
> `block_duration: "auto"` for gap-free playback in the meantime.
> `--check-config` flags channels relying on commercials.

```yaml
commercials:
  strategy: "random"            # Strategy type: random, weighted, themed, sequential
  pools:                        # Commercial pools
    - path: "/path/to/ads"
      weight: 1.0               # For weighted strategy
      tags: ["vintage", "80s"]  # For themed strategy
  deduplication:
    window: "4h"               # Don't repeat within this window
    max_repeats: 1             # Max times to repeat in window
  trimming:
    enabled: true              # Allow trimming commercials
    max_trim: "30s"           # Maximum trim amount
```

#### Commercial Strategies

**Random**: Select randomly from all pools
```yaml
strategy: "random"
```

**Weighted**: Select based on pool weights
```yaml
strategy: "weighted"
pools:
  - path: "/ads/pool1"
    weight: 0.7
  - path: "/ads/pool2"
    weight: 0.3
```

**Themed**: Select based on tags
```yaml
strategy: "themed"
pools:
  - path: "/ads/vintage"
    tags: ["vintage", "80s", "90s"]
```

**Sequential**: Play in order from specific pool
```yaml
strategy: "sequential"
pools:
  - path: "/ads/intro-sequence"
```

### Timing Configuration

```yaml
timing:
  strictness: "moderate"        # strict, moderate, relaxed
  max_nudge: "5m"              # Maximum schedule adjustment
  allow_clip: true             # Allow trimming media
```

**Strictness Levels**:
- `strict`: No timing adjustments allowed
- `moderate`: Small adjustments (default)
- `relaxed`: Flexible timing with larger adjustments

## Duration Strings

Throughout the configuration, durations use the format:
- `"30s"` - 30 seconds
- `"5m"` - 5 minutes  
- `"1h30m"` - 1 hour 30 minutes
- `"2h"` - 2 hours

`block_duration` additionally accepts `"auto"`: each block takes its
media's actual duration — episodes play back-to-back with no dead air.

## Application Settings

```yaml
app:
  database_path: "~/.local/share/whatson/whatson.db"
  log_level: "info"            # trace, debug, info, warn, error
  time_sync: true              # Enable NTP sync
  ntp_server: "pool.ntp.org"
  check_interval: 60           # Seconds between schedule checks
```

## Global Media Paths

```yaml
media_paths:
  - "/media/fallback"
  - "/media/general"
```

These paths are searched for media if not found in channel-specific sources.

## Complete Example: Classic 80s Anime Channel

```yaml
channels:
  - id: "80s-anime"
    name: "Classic Anime Hour"
    template:
      type: serialized
      block_duration: "30m"
      schedule:
        monday: ["urusei-yatsura", "lupin-iii"]
        tuesday: ["ranma-1-2", "maison-ikkoku"]
        wednesday: ["city-hunter", "fist-of-north-star"]
        thursday: ["kimagure-orange-road", "touch"]
        friday: ["bubblegum-crisis", "gunbuster"]
        saturday: ["project-a-ko", "dirty-pair"]
        sunday: ["macross", "patlabor"]
    media_sources:
      - path: "/media/anime/80s-classics"
        recursive: true
        patterns: ["*.mp4", "*.mkv", "*.avi"]
    commercials:
      strategy: "themed"
      pools:
        - path: "/media/commercials/anime-80s"
          weight: 1.0
          tags: ["anime", "80s", "japanese", "vintage"]
      deduplication:
        window: "4h"
        max_repeats: 1
      trimming:
        enabled: true
        max_trim: "30s"
    timing:
      strictness: "moderate"
      max_nudge: "5m"
      allow_clip: true

app:
  database_path: "~/.local/share/whatson/whatson.db"
  log_level: "info"
  time_sync: true
  ntp_server: "pool.ntp.org"
  check_interval: 60
```

## Complete Example: Goncharov (1973) Channel

```yaml
channels:
  - id: "goncharov-channel"
    name: "Goncharov 24/7"
    template:
      type: marathon
      block_duration: "145m"  # Exact runtime
    media_sources:
      - path: "/media/movies/goncharov-1973"
        patterns: ["*.mkv", "*.mp4"]
    commercials:
      strategy: "themed"
      pools:
        - path: "/media/commercials/70s-italy"
          tags: ["italian", "gangster", "70s", "vintage"]
        - path: "/media/interstitials/matteo-jwhj-2312"
          tags: ["matteo", "jwhj2312", "fan-theory"]
      deduplication:
        window: "24h"
        max_repeats: 0
      trimming:
        enabled: false  # Never trim Goncharov
    timing:
      strictness: "strict"  # Exact timing for this masterpiece
      allow_clip: false
```

## Complete Example: British Comedy Channel

```yaml
channels:
  - id: "brit-comedy"
    name: "British Comedy Hour"
    template:
      type: serialized
      block_duration: "30m"
      schedule:
        monday: ["the-it-crowd", "peep-show"]
        tuesday: ["black-books", "spaced"]
        wednesday: ["garth-marenghi", "look-around-you"]
        thursday: ["mighty-boosh", "nathan-barley"]
        friday: ["brass-eye", "jam"]
        saturday: ["blackadder", "fawlty-towers"]
        sunday: ["monty-python", "the-young-ones"]
    media_sources:
      - path: "/media/tv/british"
        recursive: true
    commercials:
      strategy: "weighted"
      pools:
        - path: "/media/commercials/uk-vintage"
          weight: 0.8
          tags: ["british", "uk", "vintage"]
        - path: "/media/commercials/bbc-promos"
          weight: 0.2
          tags: ["bbc", "promo"]
```

## Media Organization Best Practices

For best results, organize your media like this:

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

## Environment Variables

> **Note**: Environment variable overrides are planned but not yet implemented. Use CLI flags instead (`--config`, `--log-level`).

Planned:
- `WHATSON_CONFIG` - Path to config file
- `WHATSON_LOG_LEVEL` - Logging level
- `WHATSON_DB_PATH` - Database path

## Validation

Validate a config without starting the server:

```bash
whatson --config config/channels.yaml --check-config
```

Parsing is strict — these are hard errors:

1. **Missing required fields**: `id`, `name`, `template`, `media_sources`
2. **Unknown/misspelled keys**: rejected with the field name and the list of expected keys
3. **Tab characters**: YAML forbids tabs for indentation; the error lists the offending lines
4. **Invalid duration strings**: must match a pattern like "30m", "1h30m", or "auto"
5. **Unknown schedule template type**: must be "serialized", "marathon", or "movies"

`--check-config` additionally warns about conditions that parse but likely
misbehave: media source paths that don't exist on this host, duplicate
channel ids, empty day lists, partial slot coverage (day list shorter than
the day), and channels relying on the not-yet-implemented commercial
insertion.

Use `cargo run -- --index-only` to test media scanning against the config.

## Tips for Specific Content Types

### Anime
- Use "themed" commercial strategy with anime-specific tags
- Organize by era (80s, 90s, 2000s) for accurate period commercials
- Include OVA collection as separate marathon channel

### Movies
- Use "movies" template for variable-length content
- Consider "sequential" strategy for themed intros/intermissions
- Horror movies work well with "horror host" style commercials

### Music
- Use precise trimming (`max_trim: "5s"`) for seamless audio loops
- Schedule music that changes by time of day (Animal Crossing style)
- Consider different pools for different moods/times

### Weather Channel
- Use "relaxed" timing for ambient background content
- Layer weather clips over continuous music
- Include "Local on the 8s" style updates via commercial pools
