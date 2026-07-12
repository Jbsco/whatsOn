#!/usr/bin/env bash
#
# whatsOn — roll back to a previous release.
#
# With no argument, flips `current` to the most recent OTHER release.
# With a version argument, flips to that specific release.
# Lists available releases with --list. Never touches config or data.
#
# Env: WHATSON_HOST (default nodelab-srv), WHATSON_BASE (default /opt/whatson)
set -euo pipefail

HOST="${WHATSON_HOST:-nodelab-srv}"
BASE="${WHATSON_BASE:-/opt/whatson}"

if [ "${1:-}" = "--list" ]; then
    ssh "$HOST" "ls -1dt '$BASE'/releases/*/ | sed 's#.*/releases/##; s#/\$##'; echo; echo current: \$(basename \$(readlink -f '$BASE/current'))"
    exit 0
fi

TARGET="${1:-}"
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
