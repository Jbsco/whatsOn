# Troubleshooting Playback

Local media libraries vary widely in mastering quality, and some playback
problems are properties of the files, not of whatsOn. This page separates
the two in minutes, with the checks that have settled real cases. The rule
of thumb: a defect that follows one show or pack across both clients is the
media; a defect that follows a client or a pipeline across all media is
whatsOn.

whatsOn never modifies library files. Fixing a defective file always means
replacing it; the index picks up replacements on its own (run with
`--index-only --index-full` after replacing files in place, since the
incremental index skips known paths).

## Symptom guide

### Lip-sync drifts within an episode, identical on every client

The signature of inconsistent frame-rate mastering in a remux pack: video
stamped at a rate that does not match the recording (24.0 versus 23.976 is
the classic), so audio and video diverge progressively, about a second per
twenty minutes, in every player. Check the pack:

```sh
ffprobe -v error -select_streams v:0 \
    -show_entries stream=avg_frame_rate,r_frame_rate -of csv=p=0 <file>
```

Clean files report broadcast-standard ratios (`24000/1001`, `30000/1001`,
`25/1`). Odd duration-derived ratios, or rates that differ across episodes
of one pack, mark a bad remux. Disposition: replace the pack.

### Audio and video offset by a constant amount from the start

Container-level skew between the streams' start times:

```sh
ffprobe -v error -show_entries stream=index,codec_type,start_time \
    -of csv <file>
```

Audio and video `start_time` should match to within one frame. A large
constant difference is baked into the mux. Disposition: replace the file.

### Dialog text mistimed against speech

Subtitle tracks authored for a different cut of the release. This is not
audio desync: lips match speech, the text does not. Both clients show it,
the web by burn-in and the native client as a soft track. Disposition:
replace the subtitle track or the release; per-file subtitle offsets are
not a whatsOn feature.

### A show never appears in schedules

The indexer probes every file and skips what ffprobe cannot parse
(zero-headered, truncated, or corrupt files), logging a warning per file:

```sh
journalctl -u whatson -u whatson-index | grep -i warn
```

Disposition: re-acquire the listed files. The next index run picks up
replacements automatically.

### Grey or "Please stand by" on specific titles in the browser

Historically this class has been damaged source files or codec layouts the
streaming pipeline had to learn (multichannel audio with an undeclared
layout, ancient DivX in copy mode); the current pipeline downmixes to
stereo and gates copy mode to browser-safe codecs, so a recurring grey on
one title usually means the file itself is damaged. Probe it directly:

```sh
ffprobe -v error <file>        # errors here mean a damaged file
```

A title that probes clean but still fails is a whatsOn matter: report it
with the title's codec layout (`ffprobe -show_streams`).

### HDR content plays with washed-out colors in the browser

The server tone-maps HDR10 and HLG sources to SDR for the browser (#131).
Washed-out colors mean that step did not run. Check in this order:

1. Find that stream's line in the server journal. It ends in
   `hdr=tone-mapped`, `hdr=untouched` or `hdr=no`.
2. `hdr=untouched`: this server's ffmpeg has no `zscale` or no `tonemap`
   filter. `ffmpeg -hide_banner -filters | grep -E ' (zscale|tonemap) '`
   lists both on a build that can tone-map. Install an ffmpeg built with
   libzimg.
3. `hdr=no`: the file does not declare an HDR transfer.
   `ffprobe -show_entries stream=color_transfer` prints `smpte2084` (PQ) or
   `arib-std-b67` (HLG) for a file that does.

Dolby Vision without an HDR10 or HLG base layer (profile 5) is not
tone-mapped correctly. The native client plays HDR as mastered (mpv
tone-maps or passes through).

### An HDR title stutters in the browser

Tone-mapping runs on the CPU, after a scale down to 1080p. A 4K HDR source
needs a software HEVC decode as well, so an older server can fall under
realtime on it. Lower the channel's `transcode_resolution`, or watch that
title on the native client.

### High-bitrate 4K stutters on the native client

Direct Play carries the file's full bitrate over the network. Hardware
decode is enabled on both platforms, so sustained stutter usually means
the link (marginal wireless) rather than decode. Wired or strong wireless
links carry 4K remuxes comfortably.

## Measuring instead of guessing

Three checks that produce a mechanical verdict when a report is ambiguous.

Timestamp continuity inside a file (drift, gaps, and stream spans):

```sh
ffprobe -v error -select_streams v:0 -show_entries packet=dts_time \
    -of csv=p=0 <file> | awk 'NR==1{f=$1} {l=$1} END{print f, l, NR}'
# repeat with -select_streams a:0; spans should match within a frame
```

What the server actually sends (rules the web pipeline in or out):

```sh
curl -s -m 20 "http://<server>:3000/api/stream/<channel>" -o cap.mp4
ffprobe -v error -show_entries stream=codec_type,start_time -of csv cap.mp4
# audio and video should start together; capture again with ?sub=none to
# compare the burn and copy paths
```

Whether playback itself holds sync (rules the native pipeline in or out):

```sh
mpv --no-config --start=<offset> --mute=yes --vo=null \
    --input-ipc-server=/tmp/avsync.sock "http://<server>:3000/api/raw/<channel>" &
watch -n 10 'echo "{\"command\":[\"get_property\",\"avsync\"]}" | socat - UNIX-CONNECT:/tmp/avsync.sock'
# avsync should hold near zero; growth over minutes is real drift
```

## Re-encoding chronic offenders

Content that must transcode on every view (10-bit sources for browser
viewing, for example) can be re-encoded once instead:
`tools/transcode-archive.py` produces a browser-compatible 8-bit H.264
sibling with a quality-verification gate and archives the original to a
reversible location. See `tools/README.md`. It refuses HDR sources by
default (tone-mapping is a deliberate choice, not a default) and never
denoises.

## Reporting a whatsOn bug

If the media probes clean and the defect still reproduces, report it with:
the content's codec layout, whether it affects one client or both, the
magnitude and shape (constant from tune-in versus growing over minutes),
and whether a reload or channel switch clears it. Those four answers
usually localize a pipeline bug immediately.
