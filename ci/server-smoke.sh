#!/usr/bin/env bash
# ci/server-smoke.sh: start a built whatsOn server against generated media
# and check that it serves. Written for Linux and macOS alike: bash 3.2 and
# BSD tools are enough.
#
#   ci/server-smoke.sh <path to whatson binary>
#
# Needs ffmpeg, ffprobe and curl on PATH. SMOKE_PORT sets the port (39517).
# Exits non-zero at the first failed check and prints the server log.
set -euo pipefail

BIN="${1:?usage: server-smoke.sh <whatson binary>}"
[ -x "$BIN" ] || { echo "not executable: $BIN"; exit 2; }
BIN="$(cd "$(dirname "$BIN")" && pwd)/$(basename "$BIN")"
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
mkdir -p "$T/media/Show A" "$T/web" "$T/state"
ffmpeg -v error -f lavfi -i "testsrc2=duration=40:size=320x240:rate=10" \
    -f lavfi -i "sine=frequency=330:duration=40" \
    -c:v libx264 -preset ultrafast -pix_fmt yuv420p -g 20 -c:a aac -shortest \
    "$T/media/Show A/Show A - S01E01.mkv" < /dev/null
echo '<!doctype html><title>smoke</title>' > "$T/web/index.html"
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
app:
  database_path: "$T/state/whatson.db"
  time_sync: false
EOF

step "version and config check"
"$BIN" --version
"$BIN" --config "$T/channels.yaml" --check-config

step "index"
(cd "$T" && "$BIN" --config "$T/channels.yaml" --index-only --web-port 0) > "$T/index.log" 2>&1 \
    || { cat "$T/index.log"; fail "index run"; }
[ -s "$T/state/whatson.db" ] || fail "no database at $T/state/whatson.db"

step "start the server"
(cd "$T" && exec "$BIN" --config "$T/channels.yaml" --web-root "$T/web" --web-port "$PORT") \
    > "$T/server.log" 2>&1 &
PID=$!
up=""
for _ in $(seq 1 60); do
    if curl -fs -m 2 "$BASE/health" > "$T/health.json" 2>/dev/null; then up=1; break; fi
    kill -0 "$PID" 2>/dev/null || fail "server exited during startup"
    sleep 0.5
done
[ -n "$up" ] || fail "no answer from $BASE/health"
cat "$T/health.json"; echo
grep -q '"status":"ok"' "$T/health.json" || fail "health status"
grep -q '"library_items":1[,}]' "$T/health.json" || fail "expected one library item"

step "web root and API"
[ "$(curl -s -m 10 -o /dev/null -w '%{http_code}' "$BASE/")" = 200 ] || fail "GET /"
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

step "direct play, byte range"
code="$(curl -s -m 10 -r 0-65535 -o "$T/raw.bin" -w '%{http_code}' "$BASE/api/raw/smoke" || true)"
echo "status $code, $(size_of "$T/raw.bin") bytes"
[ "$code" = 206 ] || [ "$code" = 200 ] || fail "raw status $code"
[ "$(size_of "$T/raw.bin")" = 65536 ] || fail "raw range length"

step "server still running, then stop it"
kill -0 "$PID" 2>/dev/null || fail "server exited during the checks"
kill "$PID"; wait "$PID" 2>/dev/null || true
PID=""
echo "server smoke test passed"
