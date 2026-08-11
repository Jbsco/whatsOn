# Vendored mpv on-screen controller (OSC)

`osc.lua` is mpv's built-in on-screen controller, vendored unchanged from the
mpv source tree at tag `v0.41.0` (`player/lua/osc.lua`). The native desktop
client loads it in place of mpv's embedded copy so the controller can be
adapted per content type (#139).

- Source: <https://github.com/mpv-player/mpv/blob/v0.41.0/player/lua/osc.lua>
- sha256 as vendored, before local modifications:
  `f5de658a0248f88435ef838d17777bf71a7322b414ddc3bad9e8750bc12b88c2`
- License: the file is part of mpv (GPLv2+; mpv builds LGPLv2.1+ with
  `-Dgpl=false`) and is used under that license. The GPL v2 text is vendored
  alongside as `LICENSE`.

## How it is loaded

The client embeds this file in the binary (`include_str!`) and writes it to a
temporary path at startup, then disables mpv's built-in OSC and loads the copy:

- Linux embed (libmpv): `osc=no` plus `scripts-append=<temp path>`.
- Windows subprocess: `--osc=no --script=<temp path>`.

Loading the identical file through the script loader reproduces the built-in
OSC exactly, so the baseline is preserved by construction.

## Version pin

The script uses mpv internals that change between releases, so it is pinned to
the mpv minor the client targets (the installer resolves the runtime mpv). On
an mpv version bump, re-vendor `player/lua/osc.lua` from the matching tag and
re-apply the local modifications below.

## Local modifications (whatsOn)

Marked with `whatsOn:` comments; grep the file to find them. Broadcast
(channel) content sends `script-message whatson-osc-live yes`, and `osc_init`
then hides the transport controls that would break wall-clock playback (play
and pause, the seek bar, chapter and playlist skip) before `prepare_elements`
drops them from the render and event set. VOD (queue) content sends `no` and
keeps the full controller. Kept in both: volume, audio and subtitle track
cycling, fullscreen, title, cache, and the timecodes.
