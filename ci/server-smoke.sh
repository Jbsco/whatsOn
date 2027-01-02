#!/usr/bin/env bash
# ci/server-smoke.sh: start a built whatsOn server against generated media
# and check that it serves. Written for Linux and macOS alike: bash 3.2 and
# BSD tools are enough.
#
#   ci/server-smoke.sh <path to whatson binary> [web root]
#
# With a web root (a built frontend), it also checks that the server serves
# that index.html and its wasm unchanged. Without one it uses a placeholder.
# Needs ffmpeg, ffprobe and curl on PATH. SMOKE_PORT sets the port (39517).
# Exits non-zero at the first failed check and prints the server log.
set -euo pipefail

BIN="${1:?usage: server-smoke.sh <whatson binary> [web root]}"
[ -x "$BIN" ] || { echo "not executable: $BIN"; exit 2; }
BIN="$(cd "$(dirname "$BIN")" && pwd)/$(basename "$BIN")"
WEB="${2:-}"
if [ -n "$WEB" ]; then
    [ -f "$WEB/index.html" ] || { echo "no index.html in $WEB"; exit 2; }
    WEB="$(cd "$WEB" && pwd)"
fi
PORT="${SMOKE_PORT:-39517}"
BASE="http://127.0.0.1:$PORT"

T="$(mktemp -d "${TMPDIR:-/tmp}/whatson-smoke.XXXXXX")"
PID=""
cleanup() {
    [ -n "$PID" ] && kill "$PID" 2>/dev/null || true
    rm -rf "$T"
}
trap cleanup EXIT

step() { printf '\n== %s\n' "$*"; }
fail() {
    echo "FAIL: $*"
    [ -f "$T/server.log" ] && tail -n 25 "$T/server.log"
    exit 1
}
size_of() { wc -c < "$1" | tr -d ' '; }

step "generate one program"
mkdir -p "$T/media/Show A" "$T/state"
if [ -z "$WEB" ]; then
    WEB="$T/web"
    mkdir -p "$WEB"
    echo '<!doctype html><title>smoke</title>' > "$WEB/index.html"
fi
ffmpeg -v error -f lavfi -i "testsrc2=duration=40:size=320x240:rate=10" \
    -f lavfi -i "sine=frequency=330:duration=40" \
    -c:v libx264 -preset ultrafast -pix_fmt yuv420p -g 20 -c:a aac -shortest \
    "$T/media/Show A/Show A - S01E01.mkv" < /dev/null
# A second library folder with one program at 1 frame a second, for the
# queue stream check. Its channel is never tuned.
mkdir -p "$T/slow"
ffmpeg -v error -f lavfi -i "testsrc2=duration=120:size=320x240:rate=1" \
    -f lavfi -i "sine=frequency=330:duration=120" \
    -c:v libx264 -preset ultrafast -pix_fmt yuv420p -c:a aac -shortest \
    "$T/slow/Slow Card.mkv" < /dev/null
# #344: a program with a bitmap (PGS) subtitle track: one white box, kept
# here as base64 so that this test needs nothing to draw it.
mkdir -p "$T/boxed"
base64 -d > "$T/box.sup" <<'SUP'
UEcAAK/IAACvyBYAEwFAAPAQAACAAAABAAAAAABQAHhQRwAAr8gAAK/IFwAKAQAAUAB4AKAAPFBH
AACvyAAAr8gUAAwAAAHrgID/AiiAgP9QRwAAr8gAAK/IFQHrAAAAwAAB5ACgADwAwKABAAAAwKAB
AAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAA
wKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAqAEA
wFACAKgBAAAAqAEAwFACAKgBAAAAqAEAwFACAKgBAAAAqAEAwFACAKgBAAAAqAEAwFACAKgBAAAA
qAEAwFACAKgBAAAAqAEAwFACAKgBAAAAqAEAwFACAKgBAAAAqAEAwFACAKgBAAAAqAEAwFACAKgB
AAAAqAEAwFACAKgBAAAAqAEAwFACAKgBAAAAqAEAwFACAKgBAAAAqAEAwFACAKgBAAAAqAEAwFAC
AKgBAAAAqAEAwFACAKgBAAAAqAEAwFACAKgBAAAAqAEAwFACAKgBAAAAqAEAwFACAKgBAAAAqAEA
wFACAKgBAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAA
wKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKABAAAAwKAB
AAAAwKABAAAAwKABAABQRwAAr8gAAK/IgAAAUEcABM54AATOeBYACwFAAPAQAAEAAAAAUEcABM54
AATOeBcACgEAAFAAeACgADxQRwAEzngABM54gAAA
SUP
# 25 frames a second, for the reason given at the HDR program below.
ffmpeg -v error -f lavfi -i "testsrc2=duration=60:size=320x240:rate=25" \
    -f lavfi -i "sine=frequency=330:duration=60" -f sup -i "$T/box.sup" \
    -map 0:v -map 1:a -map 2:s -c:v libx264 -preset ultrafast -pix_fmt yuv420p -c:a aac \
    -c:s copy -metadata:s:s:0 language=eng -t 60 \
    "$T/boxed/Boxed Card.mkv" < /dev/null
# #131: an HDR10 program, when this ffmpeg can make one (libx265) and can
# tone-map it (zscale).
HDR=""
encoders="$(ffmpeg -hide_banner -encoders 2>/dev/null || true)"
filters="$(ffmpeg -hide_banner -filters 2>/dev/null || true)"
case "$encoders" in *" libx265 "*)
    case "$filters" in *" zscale "*) HDR=1 ;; esac ;;
esac
if [ -n "$HDR" ]; then
    mkdir -p "$T/hdr"
    # 25 frames a second, not 10: the transcode's first fragment ends at its
    # second key frame, 250 frames in with libx264. At 25 fps that is inside
    # the 10 s that the server sends at once; at 10 fps it took up to 14 s.
    ffmpeg -v error -f lavfi -i "smptehdbars=duration=60:size=640x360:rate=25" \
        -f lavfi -i "sine=frequency=330:duration=60" \
        -vf "zscale=tin=bt709:pin=bt709:min=bt709:rin=tv:t=smpte2084:p=bt2020:m=bt2020nc:r=tv:npl=203,format=yuv420p10le" \
        -c:v libx265 -preset ultrafast \
        -x265-params "log-level=error:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc" \
        -color_primaries bt2020 -color_trc smpte2084 -colorspace bt2020nc -c:a aac -shortest \
        "$T/hdr/HDR Card.mkv" < /dev/null
fi
# #353: a program with a text (ASS) subtitle track, whose one line paints the
# whole picture red. Made where this ffmpeg draws it: libass draws nothing on
# a machine without a font, not even a shape.
cat > "$T/painted.ass" <<'ASS'
[Script Info]
ScriptType: v4.00+
PlayResX: 320
PlayResY: 240

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Sans,20,&H000000FF,&H000000FF,&H000000FF,&H000000FF,0,0,0,0,100,100,0,0,1,0,0,7,0,0,0,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.00,0:01:00.00,Default,,0,0,0,,{\pos(0,0)\p1}m 0 0 l 320 0 320 240 0 240
ASS
# The average colour of a file's first picture, as red, green and blue.
first_rgb() {
    (ffmpeg -v error "$@" -frames:v 1 -f rawvideo -pix_fmt rgb24 - < /dev/null 2> /dev/null || true) \
        | od -An -tu1 | tr -s ' ' | sed 's/^ //'
}
TEXT=""
drawn="$(cd "$T" && first_rgb -f lavfi -i "testsrc2=size=320x240" -vf "subtitles=painted.ass,scale=1:1")"
case "$drawn" in 2[0-9][0-9]\ [0-9]\ [0-9]) TEXT=1 ;; esac
if [ -n "$TEXT" ]; then
    mkdir -p "$T/painted"
    ffmpeg -v error -f lavfi -i "testsrc2=duration=60:size=320x240:rate=25" \
        -f lavfi -i "sine=frequency=330:duration=60" -i "$T/painted.ass" \
        -map 0:v -map 1:a -map 2:s -c:v libx264 -preset ultrafast -pix_fmt yuv420p -c:a aac \
        -c:s copy -metadata:s:s:0 language=eng -t 60 \
        "$T/painted/Painted Card.mkv" < /dev/null
fi
cat > "$T/channels.yaml" <<EOF
channels:
  - id: "smoke"
    name: "Smoke"
    template:
      type: marathon
      block_duration: "auto"
      order: listed
    media_sources:
      - path: "$T/media"
        recursive: true
  - id: "slow"
    name: "Slow"
    template:
      type: marathon
      block_duration: "auto"
      order: listed
    media_sources:
      - path: "$T/slow"
        recursive: true
  - id: "boxed"
    name: "Boxed"
    subtitle_language: "eng"
    template:
      type: marathon
      block_duration: "auto"
      order: listed
    media_sources:
      - path: "$T/boxed"
        recursive: true
EOF
if [ -n "$TEXT" ]; then
    cat >> "$T/channels.yaml" <<EOF
  - id: "painted"
    name: "Painted"
    subtitle_language: "eng"
    template:
      type: marathon
      block_duration: "auto"
      order: listed
    media_sources:
      - path: "$T/painted"
        recursive: true
EOF
fi
if [ -n "$HDR" ]; then
    cat >> "$T/channels.yaml" <<EOF
  - id: "hdr"
    name: "HDR"
    template:
      type: marathon
      block_duration: "auto"
      order: listed
    media_sources:
      - path: "$T/hdr"
        recursive: true
EOF
fi
# #327: an encode of its own for each viewer until the restart further down,
# where the default takes over.
cat >> "$T/channels.yaml" <<EOF
app:
  database_path: "$T/state/whatson.db"
  time_sync: false
  transcode:
    share_channel_encodes: false
EOF

step "version and config check"
"$BIN" --version
"$BIN" --config "$T/channels.yaml" --check-config

step "index"
(cd "$T" && "$BIN" --config "$T/channels.yaml" --index-only --web-port 0) > "$T/index.log" 2>&1 \
    || { cat "$T/index.log"; fail "index run"; }
[ -s "$T/state/whatson.db" ] || fail "no database at $T/state/whatson.db"

start_server() {
    (cd "$T" && exec "$BIN" --config "$T/channels.yaml" --web-root "$WEB" --web-port "$PORT") \
        >> "$T/server.log" 2>&1 &
    PID=$!
    up=""
    for _ in $(seq 1 60); do
        if curl -fs -m 2 "$BASE/health" > "$T/health.json" 2>/dev/null; then up=1; break; fi
        kill -0 "$PID" 2>/dev/null || fail "server exited during startup"
        sleep 0.5
    done
    [ -n "$up" ] || fail "no answer from $BASE/health"
}

# #324: one encode of each kind of the test clip, faster than realtime. A
# machine with no hardware encoder runs the software one alone. The result
# file is not used by the server below, whose config sets no number.
step "capacity self-test for one encode of each kind"
"$BIN" --config "$T/channels.yaml" --self-test 1 1 --web-port 0 > "$T/selftest.log" 2>&1 \
    || { tail -n 12 "$T/selftest.log"; fail "self-test for one encode of each kind"; }
grep -E 'wanted|Slots:' "$T/selftest.log"
[ -s "$T/state/transcode_capacity.json" ] || fail "no self-test result file"

step "start the server"
start_server
cat "$T/health.json"; echo
grep -q '"status":"ok"' "$T/health.json" || fail "health status"
items=3
[ -n "$HDR" ] && items=$((items + 1))
[ -n "$TEXT" ] && items=$((items + 1))
grep -q "\"library_items\":$items[,}]" "$T/health.json" || fail "expected $items library items"

step "web root and API"
curl -fs -m 10 -o "$T/index.out" "$BASE/" || fail "GET /"
cmp -s "$T/index.out" "$WEB/index.html" || fail "GET / is not the web root's index.html"
wasm="$(ls "$WEB"/assets/*.wasm 2>/dev/null | head -n 1 || true)"
if [ -n "$wasm" ]; then
    curl -fs -m 60 -o "$T/app.wasm" "$BASE/assets/$(basename "$wasm")" || fail "GET frontend wasm"
    cmp -s "$T/app.wasm" "$wasm" || fail "frontend wasm served differs from the built file"
    echo "frontend wasm served intact, $(size_of "$wasm") bytes"
fi
curl -fs -m 10 "$BASE/api/channels" | grep -q '"name":"Smoke"' || fail "channel list"
curl -fs -m 10 "$BASE/api/channels/smoke/schedule" | grep -q '"media_title":"Show A' \
    || fail "schedule has no program from the library"

step "browser stream"
code="$(curl -s -m 20 -o "$T/stream.mp4" -w '%{http_code}' "$BASE/api/stream/smoke" || true)"
bytes="$(size_of "$T/stream.mp4")"
echo "status $code, $bytes bytes in up to 20 s"
[ "$code" = 200 ] || fail "stream status $code"
[ "$bytes" -gt 20000 ] || fail "stream too short"
ffprobe -v error -show_entries stream=codec_type -of csv=p=0 "$T/stream.mp4" | grep -q video \
    || fail "stream has no video track"

# #344: a bitmap subtitle is laid over the picture by a complex filtergraph,
# and ffmpeg takes no simple filter beside one.
step "program with a bitmap subtitle track"
# A fetch that lands in a program's last moments gets no picture, so a
# second one follows.
tracks=""
for _ in 1 2; do
    code="$(curl -s -m 10 -o "$T/boxed.mp4" -w '%{http_code}' "$BASE/api/stream/boxed" || true)"
    bytes="$(size_of "$T/boxed.mp4")"
    echo "status $code, $bytes bytes in up to 10 s"
    [ "$code" = 200 ] || fail "bitmap subtitle stream status $code"
    tracks="$(ffprobe -v error -show_entries stream=codec_type -of csv=p=0 "$T/boxed.mp4" 2> /dev/null || true)"
    case "$tracks" in *video*) break ;; esac
    sleep 2
done
grep -E "Streaming .* for channel 'boxed'" "$T/server.log" | tail -n 1 | sed -E 's/.*(video=.*)/\1/'
case "$tracks" in *video*) ;; *) fail "bitmap subtitle stream has no video track" ;; esac

# #353: the server copies a text subtitle track into a small file before
# anyone tunes in, and every stream burns in from that file.
if [ -n "$TEXT" ]; then
    step "program with a text subtitle track"
    made=""
    for _ in $(seq 1 40); do
        made="$(grep -E "Subtitle track .* copied" "$T/server.log" || true)"
        [ -n "$made" ] && break
        sleep 1
    done
    [ -n "$made" ] || fail "no subtitle file made ahead of a viewer"
    echo "$made" | sed -E 's/.*(Subtitle track)/\1/'
    # A fetch that lands in a program's last moments gets no picture, so a
    # second one follows.
    rgb=""
    for _ in 1 2; do
        curl -s -m 10 -o "$T/painted.mp4" "$BASE/api/stream/painted" || true
        rgb="$(first_rgb -i "$T/painted.mp4" -vf "scale=1:1")"
        [ -n "$rgb" ] && break
        sleep 2
    done
    [ -n "$rgb" ] || fail "text subtitle stream has no picture"
    echo "painted picture comes out as: $rgb"
    # shellcheck disable=SC2086
    set -- $rgb
    [ "${1:-0}" -ge 200 ] && [ "${2:-255}" -le 50 ] && [ "${3:-255}" -le 50 ] \
        || fail "the subtitle is not in the picture"
    count="$(grep -c -E "Subtitle track .* copied" "$T/server.log" || true)"
    [ "$count" = 1 ] || fail "subtitle track copied $count times"
else
    echo
    echo "(no text subtitle check: this ffmpeg lacks libass, or there is no font)"
fi

# #131: an HDR picture reaches a browser tone-mapped. Untouched, the red bar
# of this test card comes out brown, near 117 68 45.
if [ -n "$HDR" ]; then
    step "HDR10 program is tone-mapped"
    # A fetch that lands in a program's last moments gets no picture, so a
    # second one follows.
    rgb=""
    for _ in 1 2; do
        curl -s -m 10 -o "$T/hdr.mp4" "$BASE/api/stream/hdr" || true
        rgb="$( (ffmpeg -v error -i "$T/hdr.mp4" -vf "crop=8:8:453:86,scale=1:1" -frames:v 1 \
            -f rawvideo -pix_fmt rgb24 - < /dev/null 2> /dev/null || true) \
            | od -An -tu1 | tr -s ' ' | sed 's/^ //')"
        [ -n "$rgb" ] && break
        echo "no picture in $(size_of "$T/hdr.mp4") bytes, fetching again"
        sleep 2
    done
    [ -n "$rgb" ] || fail "HDR stream has no picture"
    echo "red bar comes out as: $rgb"
    # shellcheck disable=SC2086
    set -- $rgb
    [ "${1:-0}" -ge 150 ] && [ "${2:-255}" -le 60 ] && [ "${3:-255}" -le 60 ] \
        || fail "HDR red bar is not red"
else
    echo
    echo "(no HDR check: this ffmpeg lacks libx265 or zscale)"
fi

step "direct play, byte range"
code="$(curl -s -m 10 -r 0-65535 -o "$T/raw.bin" -w '%{http_code}' "$BASE/api/raw/smoke" || true)"
echo "status $code, $(size_of "$T/raw.bin") bytes"
[ "$code" = 206 ] || [ "$code" = 200 ] || fail "raw status $code"
[ "$(size_of "$T/raw.bin")" = 65536 ] || fail "raw range length"

# #232: video key frames far apart made one fragment larger than ffmpeg can
# write to a pipe, and that stream did not decode.
step "queue stream of a 1 fps program"
id="$(curl -fs -m 10 "$BASE/api/library?q=Slow%20Card" | grep -o '"id":"[^"]*"' | sed -n 1p | cut -d'"' -f4)"
[ -n "$id" ] || fail "library search did not find the 1 fps program"
curl -fs -m 10 -X POST -H 'Content-Type: application/json' -d "{\"media_id\":\"$id\"}" \
    "$BASE/api/queue" > /dev/null || fail "enqueue"
curl -fs -m 10 -X POST "$BASE/api/queue/start" > /dev/null || true
curl -s -m 20 -o "$T/queue.mp4" "$BASE/api/stream/queue?start=0&viewing=smoke" || true
keys="$(ffprobe -v error -select_streams v:0 -show_entries packet=flags -of csv=p=0 "$T/queue.mp4" 2>/dev/null | grep -c K || true)"
bad="$(ffmpeg -v error -i "$T/queue.mp4" -f null - 2>&1 | grep -c 'Invalid NAL' || true)"
echo "$(size_of "$T/queue.mp4") bytes, $keys key frames, $bad invalid NAL lines"
[ "$keys" -ge 1 ] || fail "queue stream has no key frame"
[ "$bad" = 0 ] || fail "queue stream does not decode"

# #120: a client's session has a queue of its own. An item put there shows in
# that session and not in the queue that everyone shares.
step "a client's session has its own queue"
before="$(curl -fs -m 10 "$BASE/api/queue" | grep -o '"uid":[0-9]*' | wc -l | tr -d ' ')"
curl -fs -m 10 -X POST -H 'Content-Type: application/json' \
    -d '{"client":"smoke-client-1","nickname":"Smoke"}' "$BASE/api/sessions" > "$T/sessions.json" \
    || fail "open a session"
grep -q "Smoke's queue" "$T/sessions.json" || fail "the new session is not listed"
curl -fs -m 10 -X POST -H 'Content-Type: application/json' -d "{\"media_id\":\"$id\"}" \
    "$BASE/api/queue?session=smoke-client-1" > /dev/null || fail "enqueue into a session"
own="$(curl -fs -m 10 "$BASE/api/queue?session=smoke-client-1" | grep -o '"uid":[0-9]*' | wc -l | tr -d ' ')"
after="$(curl -fs -m 10 "$BASE/api/queue" | grep -o '"uid":[0-9]*' | wc -l | tr -d ' ')"
echo "items: 1 expected in the session, got $own; the shared queue had $before and has $after"
[ "$own" = 1 ] || fail "the session's queue does not hold its item"
[ "$after" = "$before" ] || fail "the shared queue changed"
code="$(curl -s -m 10 -o /dev/null -w '%{http_code}' "$BASE/api/queue?session=nobody-here-1")"
[ "$code" = 404 ] || fail "an unknown session answered $code"

# #120: while clients are present in a session, only its driver changes its
# queue. The first to be there drives.
step "only a session's driver changes its queue"
present() {
    curl -fs -m 10 -X POST -H 'Content-Type: application/json' \
        -d "{\"client\":\"$1\",\"nickname\":\"$2\",\"session\":\"smoke-client-1\"}" \
        "$BASE/api/sessions/present" > /dev/null || fail "$2 could not say it is present"
}
present smoke-client-1 Smoke
present smoke-client-2 Guest
guest="$(curl -s -m 10 -o /dev/null -w '%{http_code}' -X POST \
    "$BASE/api/queue/start?session=smoke-client-1&client=smoke-client-2")"
owner="$(curl -s -m 10 -o /dev/null -w '%{http_code}' -X POST \
    "$BASE/api/queue/pause?session=smoke-client-1&client=smoke-client-1")"
echo "a joiner's change answered $guest, the driver's answered $owner"
[ "$guest" = 403 ] || fail "a joiner changed a queue it does not drive"
[ "$owner" = 200 ] || fail "the driver was refused"

# #115: the queue is saved at every change and comes back paused.
step "queue survives a restart"
uid="$(curl -fs -m 10 "$BASE/api/queue" | grep -o '"uid":[0-9]*' | sed -n 1p | cut -d: -f2)"
[ -n "$uid" ] || fail "no queue item before the restart"
kill "$PID"; wait "$PID" 2>/dev/null || true
PID=""
# #327: from this restart the default applies, one shared encode for a
# channel's viewers, for the step after this one.
grep -v -E '^  transcode:$|^    share_channel_encodes: false$' "$T/channels.yaml" > "$T/channels.new"
mv "$T/channels.new" "$T/channels.yaml"
grep -q 'share_channel_encodes' "$T/channels.yaml" && fail "the config still turns shared encodes off"
start_server
curl -fs -m 10 "$BASE/api/queue" > "$T/queue.json" || fail "queue after the restart"
cat "$T/queue.json"; echo
grep -q "\"uid\":$uid[,}]" "$T/queue.json" || fail "queue item $uid is gone after the restart"
grep -q '"playing":false' "$T/queue.json" || fail "restored queue is not paused"
curl -fs -m 10 -X POST "$BASE/api/queue/start" | grep -q '"playing":true' \
    || fail "restored queue does not start"

# #121: two viewers of one transcoded channel read from one ffmpeg. The proof
# is the server's own line for the second viewer, "joins a shared encode".
# An encode ends with its program, and the server sends ten seconds at once,
# so a pair that meets a program's last ten seconds finds nothing to join.
# Twelve seconds later the next program has started, and the pair is tried
# again.
if [ -n "$HDR" ]; then
    step "two viewers share one encode"
    joins() { grep -c 'joins a shared encode' "$T/server.log" || true; }
    joined=""
    for _ in 1 2 3; do
        before="$(joins)"
        curl -s -m 8 -o "$T/share1.mp4" "$BASE/api/stream/hdr" &
        one=$!
        sleep 2
        curl -s -m 5 -o "$T/share2.mp4" "$BASE/api/stream/hdr" &
        two=$!
        wait "$one" "$two" || true
        ok=1
        for f in share1 share2; do
            packets="$(ffprobe -v error -select_streams v:0 -show_entries packet=pts_time -of csv=p=0 \
                "$T/$f.mp4" 2> /dev/null || true)"
            [ -n "$packets" ] || ok=""
        done
        [ "$(joins)" -gt "$before" ] && joined=1
        [ -n "$joined" ] && [ -n "$ok" ] && break
        echo "no clean pair this time (joined: ${joined:-no}, both with video: ${ok:-no}), trying again"
        joined=""
        sleep 12
    done
    echo "second viewer joined the first one's encode: ${joined:-no}; viewers got $(size_of "$T/share1.mp4") and $(size_of "$T/share2.mp4") bytes"
    [ -n "$joined" ] || fail "two viewers did not share one encode"
    [ -n "$ok" ] || fail "a viewer of the shared encode got no picture"
fi

step "server still running, then stop it"
kill -0 "$PID" 2>/dev/null || fail "server exited during the checks"
kill "$PID"; wait "$PID" 2>/dev/null || true
PID=""
echo "server smoke test passed"
