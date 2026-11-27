# tools/

Operator helpers that run against the media library, separate from the
service and its packaging.

## transcode-archive.py

Quality-preserving 8-bit H.264 re-encode + original archive. Converts
always-transcode media (10-bit H.264/HEVC, AV1) into copy-capable 8-bit
H.264 so whatsOn streams them by copy instead of transcoding on every
playback, and moves each original into a same-mount holding archive.

Runs on the server, where its media mounts live. Python 3 + ffmpeg/ffprobe.
Name those mounts with `--mounts` or `WHATSON_MOUNTS` (comma-separated); the
default is `/media`, as in the example config.

### Quality contract

- No denoise/softening/detail-flattening filters, ever.
- libx264, CRF 17 (default), preset slow.
- `--tune` defaults to none (grain-preserving); `film` is fine. Do **not**
  use `animation` except for a confirmed-flat source — its deblocking
  eats the grain most anime deliberately keeps.
- 10→8-bit via zscale error-diffusion dithering.
- Every non-video stream copied untouched: all audio, soft subtitles,
  chapters, and attachments (ASS fonts).

### Safety

- **Dry run is the default.** Pass `--run` to act.
- Crash-safe: encode a temp → verify → finalize the new file → *then*
  move the original to the archive. A valid file always sits at the
  source; the original is only ever moved (atomic same-fs rename),
  never deleted.
- Idempotent/resumable: an already-archived source is skipped; an
  interrupted run is completed or cleanly redone.
- Verify gates every finalize (duration match + 8-bit-H.264 check +
  sample decode; `--verify full` decodes the whole output).
- **HDR sources are skipped** (BT.2020 PQ/HLG): they need tone-mapping,
  not a plain dither, and the UHD remuxes that carry it are pristine —
  kept as-is (whatsOn live-transcodes them). `--allow-hdr` forces them
  through anyway (wrong colors — testing only).
- `--keep-original` encodes a sibling next to the source and moves
  nothing / patches nothing — for side-by-side quality validation before
  committing. A later normal run then completes the archive move.

### Archive & playlists

- Original moves to `<mount>/transcodes/<original-relative-path>/<file>` —
  same filesystem (instant, reversible), outside media sources and NFS
  exports.
- The re-encode gets a suffix (default `.h264-8b-crf17`, plus `-<tune>`
  when a tune is set — so the recipe per file is auditable from the
  name), so playlist
  entries pointing at it are rewritten across the video playlist roots
  (`<mount>/shows`, `<mount>/movies`); the music tree is never touched.
  `--no-playlist-patch` to skip.

### Usage

```bash
# Inspect the plan (dry run) on the audit CSV, 10-bit only:
./transcode-archive.py --from-csv results.csv --limit 20

# Run it, low priority so it coexists with live streaming:
nice -n 19 ionice -c3 ./transcode-archive.py --from-csv results.csv --run

# Or scan a subtree directly instead of using the audit CSV:
nice -n 19 ionice -c3 ./transcode-archive.py --scan /media/shows/some-show --run
```

Quality-preserving encodes run near 1× realtime, so the full 10-bit set
is a multi-day/week batch — run it detached, raise `--jobs` cautiously
(each job competes with live whatsOn transcodes for CPU), and end with a
`POST /api/schedule/refresh` nudge so the index picks up the swaps.
