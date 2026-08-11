# Roadmap

Active work is tracked in the issue tracker; this file records what is
built and the standing directions.

## Complete

- Foundation: typed domain models, ffprobe indexing into SQLite
  (incremental, with a daily timer and startup backfill), YAML
  configuration with strict validation, deterministic schedule engine
  (config plus wall clock derives the current block; generated schedules
  persist for warm starts).
- Channels: serialized, marathon, and movies templates; fixed or
  auto-sized blocks; broadcast-day anchoring; playlist-scoped sources;
  per-channel languages; bump insertion with show-affinity selection on
  auto chains.
- Browser client: Dioxus WASM app with the guide, persistent slot-tracked
  player, MSE streaming (copy or transcode per file, VAAPI with CPU
  fallback, subtitle burn-in), track selection, the ad-hoc VOD queue with
  seek, and self-healing playback.
- Configuration GUI: channel builder with validation, slug preview,
  snapshots and export, viewer-guarded apply.
- Native desktop clients (Linux and Windows): clients of the central
  server with Direct Play of original bytes through embedded mpv, hardware
  decode, per-content on-screen controls, app fullscreen, window
  persistence, viewing leases, and one-click self-update.
- Operations: release-directory deploys with atomic flip and rollback,
  per-merge rolling releases, version-matched client artifacts with
  generated install scripts, health and viewer reporting, CI gating every
  change with the same script developers run locally.

## Directions

- Multi-client queue model: per-client sessions with an opt-in shared
  session for watch parties (#120), building on queue persistence (#115)
  and state push (#41).
- Accounts: persistent identities and roles beyond the trusted-network
  model (#70); per-channel chat rides on identity (#48).
- Encode fan-out: one transcode shared by all viewers of a channel (#121).
- Web client build-version guard, so a stale bundle never storms a newer
  server (#119), and closing the deploy guard's queue-viewer blind spot
  (#113).
- Playback polish: residual grey-frame and splice hiccups on the browser
  paths (#40, #109, #116, #128), HDR tone-mapping for the live transcode
  (#131), mobile audio sync (#81).
- Configuration UI: real time-slot management (#45).
- Public readiness: keeping real media titles out of tracked content and
  history (#57).

## Scope

This project targets local network deployment: a single server process
serving a household. The goal is a focused, well-built TV station emulator
with a clean UI, responsive design, and reliable playback. Features are
chosen for practical utility, not breadth.

Explicitly out of scope: cloud hosting, mobile-native apps, smart TV apps,
social features beyond watch-party chat, plugin systems, AI/ML features,
and recording/DVR. The web interface is responsive and works in mobile
browsers; no dedicated mobile app is needed.
