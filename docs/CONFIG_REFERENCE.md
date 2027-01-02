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
    transcode_resolution: "720p" # Optional: Max height when transcoding (1080p/720p/480p...).
                                 # HDR sources are tone-mapped at 1080p or below in any case.
    mature: false               # Optional: hidden by the client-side kid-mode filter
    commercials:                # Optional: bump/commercial pools (see below)
    timing:                     # Optional: Timing settings
```

Unknown keys anywhere in the file are rejected with an error naming the
field, a misspelled key is never silently ignored. YAML forbids tab
characters for indentation; parse errors list the offending lines when the
file contains tabs.

### Schedule Templates

#### Serialized (Regular TV Schedule)

Different shows each day in fixed time blocks:

```yaml
template:
  type: serialized
  block_duration: "30m"       # Duration string: s, m, h, d, or "auto"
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
runs of non-alphanumerics collapse to hyphens), `some-show` matches a
`Some Show/` directory. Exact name matches beat prefix matches beat
substring matches, so `show` selects a `Show/` directory over
`Show Sequel/` when both exist; use a more specific slug (`show-sequel`)
to target the latter.

**Episode progression**: every scheduled airing of a show advances one
episode (path order), across the day and across weeks, computed from
config + date alone, so a server restart never loses the position. When a
show runs out of episodes it wraps to the first.

**Slot wrapping**: with fixed `block_duration`, slot 0 is the anchor
(midnight, or `schedule_start` when set) and the day has
`24h / block_duration` slots. A day list shorter than that wraps back to
its start, a 36-entry list at 30m covers 18 hours, then replays from the
first entry. `--check-config` reports per-day slot coverage.

**Broadcast-day anchor** (`schedule_start`): interprets the schedule on
the server's local wall clock with slot 0 at the given time (`"HH:MM"`).
Hours before the anchor belong to the *previous* day's lineup, e.g. with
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

Episodes rotate in path order and continue across days, midnight does not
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

#### Time-of-Day Music Rotation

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
      - path: "/media/music/hourly-themes"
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
        - path: "/media/music/lounge-mix"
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
- Background music: lounge mixes, smooth jazz, ambient, vaporwave
- Weather clips: Local forecasts, radar loops, international weather
- Interstitials: periodic forecast-update clips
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

Gracefully ignored if the media lacks the specified track, e.g., AVI
files with hardcoded subtitles, or files with only one audio track.

**Subtitle choice**: among a file's tracks, dialogue goes before a track that
translates signs and songs alone, and before captions of a dub. Titles say
which is which ("Full", "Dialogue", "Signs & Songs", "SDH"). Where they do
not, a track with under a third of another's lines counts as signs. Text
subs go before bitmap ones, and commentary is never picked. A track needs no
correct label:

- With no language label, a track is used unless its title names another
  language, or the audio is in the wanted language already.
- With another language's label, a track is used if its title names the
  wanted one.
- With nothing else in a file, a text track labelled with the audio's
  language is used, since such a label is often a mistake. A transcript of
  the audio is then shown in its place.

A viewer's pick in the track menu goes before all of this.

**Web streaming**: the matching audio track is selected, and subtitles are
burned into the video. Text subs (ASS/SRT) render fully via libass -
styling, positioning, fonts. Bitmap subs (PGS/VobSub) are overlaid. Subtitle
burn-in forces video transcoding on the CPU encoder (the subtitle filter
chain is routed off the hardware path). The native player selects tracks
directly and never transcodes.

**Subtitle files**: a text track and its fonts are copied once into a small
file in `subtitles/` beside the database, and streams burn in from that. Each
channel with a subtitle language gets them for the program on now and the
next one. The folder takes up to 1 GB, and files used longest ago go first.
It can be deleted at any time.

A Matroska file with a complete index of its subtitle lines needs short reads
alone, and mkvmerge writes one by default. Other files are read whole once,
which takes minutes for a large video. A viewer who tunes in before that is
done waits for it.

### Media Sources

```yaml
media_sources:
  - path: "/path/to/media"      # Required: directory, single file, or playlist
    recursive: true             # Optional: Scan subdirectories (default: true)
    patterns:                   # Optional: File patterns to match
      - "*.mp4"
      - "*.mkv"
      - "*.avi"
      - "*.mp3"                # For music channels
      - "*.flac"               # Lossless audio
      - "*.ogg"                # Ogg Vorbis
    exclude:                    # Optional: per-channel path narrowing
      - "Franchise Reboot"      # text found anywhere in a path
      - "Reboot*S01E0?"         # or a pattern: * any run, ? one character
```

`path` accepts three forms:

- A directory, scanned with `patterns` (and `recursive`).
- A single media file, used directly with no scanning.
- An `.m3u`/`.mpcpl` playlist: the source is scoped to the playlist's
  entries, matched by file basename beneath the playlist's directory, so a
  curated subset of a larger library can drive a channel. The playlist
  file's name (minus extension) also acts as a schedulable show slug.

`exclude` removes any file whose full path contains one of the strings
(case-insensitive) from this channel's view only; the file stays indexed
for other channels and the queue. An entry with `*` or `?` in it is a
pattern found anywhere in the path: `*` stands for any run of characters
and `?` for exactly one. So `"Reboot*S01E0?"` takes episodes 1 to 9 of a
reboot's first season off the channel and leaves its other seasons.

In the Channel Builder each source is a row with its path, a Subfolders
switch for `recursive`, and its excludes, one a line. `patterns` is not
shown there and is kept as written.

### Commercial and Bump Configuration

On channels with `block_duration: "auto"`, one item from the pools plays
between programs. Selection is show-affinity aware: a bump whose filename
references the upcoming show is preferred at that junction, a bump for the
outgoing show or a generic bump may play earlier, and a bump referencing
any other show never airs there. Affinity matches direct names (articles
stripped), configured aliases, and derived acronyms (the word "to"
contributes "2"). Fixed-duration blocks do not insert breaks; pools are
ignored there and `--check-config` warns.

```yaml
commercials:
  strategy:                     # Tagged form: type + its fields
    type: themed
    theme_tags: ["retro", "station-id"]
  pools:                        # The files eligible for insertion
    - path: "/media/bumps"
      tags: ["retro", "station-id"]
  show_aliases:                 # Extra names bump filenames may use
    night-host-coast-to-coast: ["night-host", "nhc2c"]
  deduplication:
    window: "4h"                # Don't repeat within this window
    max_repeats: 1              # Max times to repeat in window
  trimming:
    enabled: true               # Allow trimming commercials
    max_trim: "30s"             # Maximum trim amount
```

Strategy variants (tagged):

```yaml
strategy:
  type: random
```

```yaml
strategy:
  type: weighted
  weights:
    "/media/bumps/pool-a": 0.7
    "/media/bumps/pool-b": 0.3
```

```yaml
strategy:
  type: themed
  theme_tags: ["retro", "station-id"]
```

```yaml
strategy:
  type: sequential
  pool_id: "intro-sequence"
```

`pools` and `show_aliases` drive the auto-chain insertion described above.
The `strategy`, `deduplication`, and `trimming` fields are parsed and
validated but do not change auto-chain bump selection today; they feed the
gap-filler machinery, which is not part of the playback path.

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
media's actual duration, episodes play back-to-back with no dead air.

## Application Settings

```yaml
app:
  database_path: "~/.local/share/whatson/whatson.db"
  log_level: "info"            # trace, debug, info, warn, error
  time_sync: true              # Enable NTP sync
  ntp_server: "pool.ntp.org"
  check_interval: 60           # Seconds between schedule checks
  queue_audio_language: "jpn"  # Optional: queue default audio track
  queue_subtitle_language: "eng"  # Optional: queue default subtitles
  # management_networks:       # Optional fence for the mutating API
  #   - "192.168.1.0/24"       # (config edits, apply, queue changes).
  #   - "10.8.0.5"             # Empty/absent = off. Loopback always
                               # passes; watching is never fenced.
```

A leading `~` in `database_path` is read as the home directory of the account
the server runs under. A relative path is taken from the working directory.
When its directory already exists under a directory named `~` in the working
directory, the server keeps its database there and logs a warning. Under the
shipped systemd units the server can write only in `/var/lib/whatson` and
`/etc/whatson`, so a deployed server sets an absolute path there.

The ad-hoc queue has no channel configuration, so `queue_audio_language`
and `queue_subtitle_language` supply its default track selection.

### Weather

The guide page can show current weather for one place. It is off unless
configured, and the config page has the same settings with a place search.

```yaml
app:
  weather:
    enabled: true
    location: "Greenwich, England"   # shown with the reading
    latitude: 51.48
    longitude: 0.0
    units: celsius                   # or fahrenheit
    # refresh_minutes: 15
```

| Key | Meaning |
|---|---|
| `enabled` | `true` shows the weather section. Default `false`. |
| `location` | Place name shown with the reading. |
| `latitude`, `longitude` | Where the reading is for. Set both or neither. |
| `units` | `celsius` (default), with wind in km/h, or `fahrenheit`, with wind in mph. |
| `refresh_minutes` | Minutes between readings. Default 15, least 5. |
| `endpoint` | Forecast API. Default `https://api.open-meteo.com`. |
| `geocoding_endpoint` | Place search API. Default `https://geocoding-api.open-meteo.com`. |

With `location` set and no coordinates, the server looks that name up when it
starts, takes its first match and logs which place that was. Set coordinates
when a name has several matches.

Each deployment picks its own units: a server set to `units: fahrenheit`
shows Fahrenheit and mph to every client. A reading has temperature,
conditions, and wind speed with its direction.

Open-Meteo bases current conditions on 15-minute model data, so a shorter
`refresh_minutes` mostly fetches a reading that has not changed. Its free API
allows fewer than 10,000 requests a day, and a 5-minute interval makes 288.

Readings come from [Open-Meteo](https://open-meteo.com/), which needs no key
or account and covers every country. Its server is open source, so both
endpoints can point at a self-hosted one. Open-Meteo's free API is for
non-commercial use and asks for attribution, which the weather section shows.

What enabling it sends: the server asks the forecast API for those
coordinates once every `refresh_minutes`. It asks the place search API for a name
when one is searched on the config page or has to be looked up at start.
Browsers and native clients never contact either API. With weather off, the
server contacts neither.

A change takes effect when the config is applied, as for every setting.

### Transcode capacity

```yaml
app:
  transcode:
    hardware: 2         # Optional: hardware encodes wanted at once
    software: 5         # Optional: software encodes wanted at once
    share_channel_encodes: false  # Optional: an encode of its own for each viewer
```

Without either number, the server runs at most 2 encodes on its hardware
encoder and 3 on its CPU, and it starts no test by itself. A number that is
left out is that built-in one.

With a number set, the server tests itself. It makes one 1080p test clip
and encodes it several times at once with the encoders that streams use:
first on the hardware encoder alone, then on the CPU alone, then both
together. A count passes when its slowest encode runs at 1.3 times realtime
or better. From that it sets three limits: hardware encodes, software
encodes, and both together.

The result is kept in `transcode_capacity.json` beside the database, so a
restart does not test again. Other numbers, or another ffmpeg version, make
it test again. Until a result exists, the built-in limits apply, and never
more of a kind than its number.

The test runs a few seconds after a start that has no result for the
configured numbers, and never while someone is watching. It takes from ten
seconds to a few minutes. Run it by hand with:

```sh
whatson --config /etc/whatson/channels.yaml --self-test
```

That prints the result, keeps it, and exits 1 when the machine cannot run
what is asked. `--self-test 2 6` tests for 2 hardware and 6 software encodes
whatever the config says.

The Config page shows the last result. Its "Test now" button tests the
numbers in its fields, applied or not, so they can be tried first. When
those numbers are applied later, that result is used without another test.

Streams with burned-in subtitles always use the CPU, so `software` is also
the most such streams at once. Streams that are copied without transcoding
take no slot.

The test never starts more hardware encodes than `hardware`. Some GPU
drivers fail or crash when asked for more encode sessions than they have, so
raise it past 2 only for a GPU that is known to take more. `hardware: 0`
turns hardware encodes off. A machine with no hardware encoder runs every
transcode on its CPU.

Configs from earlier releases still load: `streams` is read as `software`,
and `hardware_most` as `hardware`.

What the test does not measure: sources above 1080p, HEVC decoding, and HDR
tone-mapping all cost more than its test clip.

`share_channel_encodes` is on unless set to `false`. With it on, viewers of
one channel who need a transcode share one ffmpeg and one encoder slot. The
server keeps that encode's last twenty seconds. A new viewer gets the last
eight, then each new piece as it is made, with times moved so that every
viewer's stream starts at zero.

A viewer who picks another audio track, other subtitles or another height
gets an encode of their own. Channels whose files are copied without
transcoding are not affected, and neither is the queue, whose playhead
belongs to each client. An encode stops eight seconds after its last viewer
leaves, or when its program ends.

A shared encode differs from a private one in two ways: it has a key
frame every two seconds, and it reads its source at realtime where a
private one reads at 1.1 times realtime.

## Global Media Paths

```yaml
media_paths:
  - "/media/fallback"
  - "/media/general"
```

These paths are searched for media if not found in channel-specific sources.

## Complete Example: Weekday Serial Channel

```yaml
channels:
  - id: "weekday-serials"
    name: "Weekday Serials"
    audio_language: "jpn"
    subtitle_language: "eng"
    template:
      type: serialized
      block_duration: "30m"
      schedule:
        monday: ["space-opera", "mecha-serial"]
        tuesday: ["detective-drama", "adventure-serial"]
        wednesday: ["sitcom-a", "sitcom-b"]
        thursday: ["quiz-show", "panel-show"]
        friday: ["sketch-comedy", "cooking-show"]
        saturday: ["cartoon-block-a", "cartoon-block-b"]
        sunday: ["nature-documentary", "music-videos"]
    media_sources:
      - path: "/media/shows"
        recursive: true
        patterns: ["*.mp4", "*.mkv", "*.avi"]
    commercials:
      strategy:
        type: themed
        theme_tags: ["retro", "station-id"]
      pools:
        - path: "/media/bumps"
          tags: ["retro", "station-id"]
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

One film on repeat, with themed interstitials between showings:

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
      strategy:
        type: themed
        theme_tags: ["vintage", "intermission"]
      pools:
        - path: "/media/interstitials/vintage"
          tags: ["vintage", "intermission"]
      deduplication:
        window: "24h"
        max_repeats: 0
      trimming:
        enabled: false  # Never trim Goncharov
    timing:
      strictness: "strict"  # Exact timing for this masterpiece
      allow_clip: false
```

## Complete Example: Comedy Block

```yaml
channels:
  - id: "comedy-block"
    name: "Comedy Block"
    template:
      type: serialized
      block_duration: "30m"
      schedule:
        monday: ["sitcom-a", "sketch-comedy"]
        tuesday: ["sitcom-b", "panel-show"]
        wednesday: ["mockumentary", "quiz-show"]
        thursday: ["sitcom-a", "panel-show"]
        friday: ["sketch-comedy", "mockumentary"]
        saturday: ["sitcom-b", "quiz-show"]
        sunday: ["sitcom-a", "sitcom-b"]
    media_sources:
      - path: "/media/comedy"
        recursive: true
    commercials:
      strategy:
        type: random
      pools:
        - path: "/media/bumps/vintage"
          tags: ["vintage"]
        - path: "/media/bumps/promos"
          tags: ["promo"]
```

## Media Organization Best Practices

For best results, organize your media like this:

```
/media/
├── anime/
│   ├── 80s-classics/
│   │   ├── space-opera/
│   │   ├── detective-drama/
│   │   └── adventure-serial/
│   ├── 90s-classics/
│   │   ├── some-show/
│   │   └── mecha-serial/
│   └── ovas/
├── movies/
│   ├── cult/
│   ├── goncharov-1973/
│   └── classics/
├── tv/
│   ├── british/
│   │   ├── sitcom-a/
│   │   └── sketch-comedy/
│   └── american/
├── music/
│   ├── hourly-themes/
│   ├── lounge-mix/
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

Parsing is strict, these are hard errors:

1. **Missing required fields**: `id`, `name`, `template`, `media_sources`
2. **Unknown/misspelled keys**: rejected with the field name and the list of expected keys
3. **Tab characters**: YAML forbids tabs for indentation; the error lists the offending lines
4. **Invalid duration strings**: must match a pattern like "30m", "1h30m", or "auto"
5. **Unknown schedule template type**: must be "serialized", "marathon", or "movies"

`--check-config` additionally warns about conditions that parse but likely
misbehave: media source paths that don't exist on this host, duplicate
channel ids, empty day lists, partial slot coverage (day list shorter than
the day), and channels whose commercial pools cannot take effect (pools
only insert on `block_duration: "auto"` chains).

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
- Schedule music that rotates by time of day
- Consider different pools for different moods/times

### Weather Channel
- Use "relaxed" timing for ambient background content
- Layer weather clips over continuous music
- Include periodic forecast-update clips via commercial pools
