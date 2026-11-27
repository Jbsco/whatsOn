#!/usr/bin/env bash
#
# whatsOn — roll back to a previous release.
#
# With no argument, flips `current` to the most recent OTHER release.
# With a version argument, flips to that specific release.
# Lists available releases with --list. Never touches config or data.
#
# Like deploy, the restart is gated on active viewers unless --force is given.
# A rollback is usually reactive to a broken release, so --force is common here.
#
# Settings (WHATSON_HOST, WHATSON_BASE) come from the environment, a local
# deploy.env, or generic defaults: see deploy-env.sh.
set -euo pipefail

# shellcheck source=packaging/deploy-env.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/deploy-env.sh"

if [ "${1:-}" = "--list" ]; then
    ssh "$HOST" "ls -1dt '$BASE'/releases/*/ | sed 's#.*/releases/##; s#/\$##'; echo; echo current: \$(basename \$(readlink -f '$BASE/current'))"
    exit 0
fi

# Parse args: an optional version target and/or --force, in any order.
FORCE=0
TARGET=""
for a in "$@"; do
    case "$a" in
        --force) FORCE=1 ;;
        *) TARGET="$a" ;;
    esac
done

# Preflight: don't interrupt active viewers unless forced.
echo "--> checking for active viewers"
ACTIVE="$(ssh "$HOST" "curl -fs --max-time 3 http://127.0.0.1:${WHATSON_PORT:-3000}/health 2>/dev/null | sed -n 's/.*\"active_streams\":\([0-9]*\).*/\1/p'" || true)"
if [ -n "$ACTIVE" ] && [ "$ACTIVE" -gt 0 ] 2>/dev/null; then
    if [ "$FORCE" -eq 1 ]; then
        echo "    $ACTIVE active stream(s) — --force given, rolling back anyway"
    else
        echo "ERROR: $ACTIVE client stream(s) in flight. Aborting. Re-run with --force to roll back now."
        exit 3
    fi
fi
ssh -t "$HOST" "bash -s" <<EOF
set -euo pipefail
BASE='$BASE'
CUR="\$(basename \$(readlink -f "\$BASE/current"))"
if [ -n "$TARGET" ]; then
    DEST="$TARGET"
else
    # most recent release that isn't current
    DEST="\$(ls -1dt "\$BASE"/releases/*/ | sed 's#.*/releases/##; s#/\$##' | grep -vx "\$CUR" | head -1)"
fi
[ -n "\$DEST" ] || { echo "no other release to roll back to"; exit 1; }
[ -d "\$BASE/releases/\$DEST" ] || { echo "release \$DEST not found"; exit 1; }
echo "rolling back: \$CUR -> \$DEST"
ln -sfn "\$BASE/releases/\$DEST" "\$BASE/current.new" && mv -Tf "\$BASE/current.new" "\$BASE/current"
sudo systemctl restart whatson
sleep 2
echo "current -> \$(readlink "\$BASE/current")"
echo "status  -> \$(systemctl is-active whatson)"
EOF
