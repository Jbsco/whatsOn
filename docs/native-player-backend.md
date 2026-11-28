# whatsOn Native Player, Backend & Embedding Selection

This records the outcome of the video-backend and embedding investigation for
the native desktop client: how it decodes and displays video, behind the
backend-agnostic player seam. The as-built architecture is described in
`ARCHITECTURE.md`; this document keeps the selection rationale. Tracks #132.

## Decision

- **Backend: libmpv, via the `libmpv2` crate's render API.** libmpv decodes the
  original file (HEVC / 10-bit / HDR / 4K60) in-process and renders into an
  OpenGL context the application owns. Load/seek/pause/track control and events
  (end-of-file, property changes) use libmpv's client API directly, no
  subprocess, no socket.
- **Embedding: an application-owned GL surface layered with the Dioxus webview**,
  positioned onto the page's `#player-slot` and tracked like the web slot
  positioner. Dioxus 0.7 exposes the raw window handle (desktop `Config` /
  `use_window`) and supports child-window layering, which is the basis for
  placing the surface alongside the webview UI.
- **Bring-up / fallback: the mpv subprocess (`--wid`).** The existing
  `MpvBackend` stub (subprocess + IPC) is kept as a quick bring-up and debugging
  path on X11 and Windows. It is not the cross-platform target, mpv's `--wid`
  embedding is not implemented on Wayland.
- **Alternative of record: GStreamer (`gstreamer-rs`).** Equivalent capability
  via `appsink` → texture or `gtk4paintablesink`; heavier to assemble and less
  uniform across platforms. Held in reserve if libmpv linking or licensing
  proves a problem.
- **Future: compositing into a GPU-rendered UI.** When Dioxus's native renderer
  (Blitz/wgpu) is production-ready, libmpv's render output can composite into the
  scene as a texture with no overlay window. Blitz is experimental today, so this
  is deferred; the render-API choice is forward-compatible with it.

The player seam is unchanged by the choice: `PlayerController` speaks intents
(tune/seek/pause/track/advance) to whichever backend is wired.

## Constraints (from the plan)

- Client of the central server; Direct Play of the original file over HTTP
  (`/api/raw/{channel}`); no client-side media mounts.
- An embedded, persistent player matching the web client (overlay controls; VOD
  seek for the queue, none for channels).
- Targets Linux (Manjaro/Arch, X11 and Wayland, and Ubuntu) and Windows 10.
- Performance and quality first: 4K60, HDR, 10-bit, HEVC, at full source quality.

## Why libmpv's render API over the mpv subprocess

- **Wayland.** mpv's `--wid` window embedding is implemented for X11, Win32, and
  Cocoa but not Wayland; on Wayland the documented approach is the render API
  with an application-managed GL context. Arch/Manjaro increasingly default to
  Wayland, so the subprocess-`--wid` path cannot be the primary. The render API
  is uniform across Wayland, X11, and Windows because rendering happens in a
  surface the app owns.
- **In-process control and events.** The client API gives real
  command/property/event access, e.g. observing end-of-file to drive queue
  advance, in-process. The subprocess stub reads a single reply line per command
  and has no event loop; the render-API path removes that limitation and the
  per-OS IPC transport (Unix socket vs named pipe) entirely.
- **One persistent context.** A single render context lives for the app's
  lifetime and is drawn into the current slot, giving the persist-across-tabs
  behavior the web client has.
- **Precedent.** A production web-UI streaming application ships on
  `libmpv2` with this render approach; the pattern is proven in the field.
- **Direct Play composes cleanly.** libmpv opens the `/api/raw/{channel}` URL and
  seeks by byte-range exactly as the mpv binary would; the byte-source design is
  unchanged.

## Options evaluated

| Backend | Decode capability | Embedding fit | Effort / deps | Notes |
|---|---|---|---|---|
| **libmpv render API** (`libmpv2`) | full (mpv engine) | GL surface the app owns, uniform on Wayland/X11/Windows | link libmpv; render loop | selected; shipping precedent |
| mpv subprocess (`--wid`) | full (mpv engine) | X11/Windows only, **no Wayland** | lowest (current stub) | bring-up/fallback |
| GStreamer (`gstreamer-rs`) | full (VAAPI etc.) | `appsink`→texture, or GTK sink (GTK-only) | assemble pipeline; heavier | alternative of record |
| ffmpeg-direct (`ffmpeg-next`) | full (manual) | render your own frames | highest, build the player | rejected (reinvents mpv) |

| Embedding | How | Verdict |
|---|---|---|
| App-owned GL surface layered with the webview | libmpv render / GStreamer GL into a native surface tracked to `#player-slot` (Dioxus raw window handle) | selected, uniform, persistent |
| mpv `--wid` child window | mpv draws into a child window id | fallback, no Wayland |
| Composite into a wgpu/Blitz-native UI | libmpv/wgpu texture into the Dioxus scene | future, Blitz not production-ready |

## Embedding: known caveats

The GL surface is a native layer positioned over the webview's `#player-slot` and
tracked through scroll/resize/layout. Known, accepted caveats, the same ones
comparable apps live with:
- HTML cannot draw over the video region (z-order); UI chrome sits around the
  slot, and mpv's on-screen controller draws the in-video controls.
- Slot tracking during fast scroll is best-effort.
- On Wayland with some GPU drivers (notably NVIDIA), EGL/dmabuf paths have rough
  edges to verify per driver.

## Licensing

mpv/libmpv is GPLv2+ by default and can be built LGPLv2.1+ (`-Dgpl=false`).
whatsOn's own source is AGPL-3.0-or-later, which combines with GPLv3 code
(mpv's GPLv2+ at version 3) and with LGPL code, so the combination is
distributable either way.

As shipped: the Linux client dynamically links the
system libmpv (a runtime dependency, not bundled), the Windows artifact
bundles an upstream GPL mpv build as a separate program, and both binaries
embed mpv's on-screen-controller script (`assets/osc/`). The release
artifacts therefore carry a third-party notice with the GPL text and source
pointers (written by `packaging/build-clients.sh`), and the vendored script
keeps the GPL text beside it in the repository.

## Impact on the plan

- The leading backend is libmpv (render API); the subprocess `MpvBackend` stub is
  the bring-up/fallback, not the target. The `PlayerBackend` additions
  (pause/seek/events) are implemented against the libmpv client API rather than
  socket IPC.
- The per-OS IPC-transport work (Unix socket vs named pipe) is dropped in favor
  of in-process calls; the cross-platform effort shifts to the GL surface and
  slot layering.
- The Direct Play endpoint, the client-of-central model, and the phased plan are
  otherwise unchanged.

## Prototype acceptance (before committing the choice)

A minimal spike to confirm the decision on real hardware:
1. A Dioxus 0.7 desktop app creates a native GL surface layered with the webview
   and tracked to a slot rectangle.
2. The `libmpv2` render API plays a 4K60 HEVC/HDR file fetched by HTTP Direct
   Play into that surface, hardware-decoded, at full quality with no buffering on
   a wired LAN.
3. The surface persists and resumes correctly across a tab switch.
4. Verified on Linux X11, Linux Wayland, and Windows 10.
5. The control overlay (mpv's OSC to start) fades when the cursor is idle, scales
   with the surface, and receives input under the webview layering (hover reveals
   it; click/drag seeks), the in-video overlay UX the web client provides.

If (4) surfaces a blocking Wayland/driver issue, the GStreamer alternative or a
per-platform fallback is reconsidered.

## References

- mpv GUI embedding on Wayland (unimplemented `--wid`):
  <https://github.com/mpv-player/mpv/issues/1242>,
  <https://github.com/mpv-player/mpv/issues/9654>
- mpv render API (render.h / OpenGL):
  <https://github.com/mpv-player/mpv-examples/blob/master/libmpv/README.md>
- `libmpv2` crate (render API + events):
  <https://crates.io/crates/libmpv2>
- Dioxus desktop child-window / wgpu layering:
  <https://github.com/DioxusLabs/dioxus/issues/892>,
  <https://github.com/DioxusLabs/dioxus/issues/3086>
- Dioxus native renderer (Blitz, experimental):
  <https://github.com/DioxusLabs/blitz>
- GStreamer GTK4 paintable sink / appsink:
  <https://gstreamer.freedesktop.org/documentation/gtk4/index.html>,
  <https://gstreamer.pages.freedesktop.org/gstreamer-rs/stable/latest/docs/gstreamer_app/>
- mpv licensing (GPL/LGPL, `-Dgpl=false`):
  <https://github.com/mpv-player/mpv/issues/2033>
