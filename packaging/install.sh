#!/usr/bin/env bash
#
# whatsOn — server setup. Idempotent and CONFIG-SAFE: safe to run again
# after a version bump. A re-run keeps what the host set for itself:
#   - /etc/whatson/channels.yaml is never overwritten;
#   - the service account and the owner of /opt/whatson stay as installed,
#     unless WHATSON_USER or DEPLOY_USER names another;
#   - a unit file that changes is first saved under
#     /etc/whatson/unit-backups, and the mounts the old one waited for move
#     into a drop-in that this script writes once and never touches again;
#   - a unit file with other settings of its own is left as is, unless
#     WHATSON_REPLACE_UNITS=1 asks for its replacement.
#
# Run on the SERVER with sudo privileges available. After this, use
# deploy.sh (from the build machine) to push releases — no root needed
# for upgrades except the single `systemctl restart` deploy.sh performs.
#
# Env overrides:
#   WHATSON_USER   service account to create/use (default: the installed
#                  unit's User, else whatson)
#   DEPLOY_USER    account that owns /opt/whatson for pushes (default: its
#                  current owner, else $SUDO_USER or the current user)
set -euo pipefail

UNIT_DIR=/etc/systemd/system
BACKUP_DIR=/etc/whatson/unit-backups
if [ -z "${WHATSON_USER:-}" ] && [ -f "$UNIT_DIR/whatson.service" ]; then
    WHATSON_USER="$(sed -n 's/^User=//p' "$UNIT_DIR/whatson.service" | head -1)"
fi
WHATSON_USER="${WHATSON_USER:-whatson}"
if [ -z "${DEPLOY_USER:-}" ] && [ -d /opt/whatson ]; then
    DEPLOY_USER="$(stat -c %U /opt/whatson)"
fi
DEPLOY_USER="${DEPLOY_USER:-${SUDO_USER:-$USER}}"
REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

echo "==> whatsOn install"
echo "    service user : $WHATSON_USER"
echo "    deploy owner : $DEPLOY_USER (owns /opt/whatson for pushes)"

# 1. Service account (system user, no login, no home)
if ! id "$WHATSON_USER" &>/dev/null; then
    sudo useradd --system --no-create-home --shell /usr/sbin/nologin "$WHATSON_USER"
    echo "    created system user $WHATSON_USER"
fi
# VAAPI: service user needs the render group
if getent group render &>/dev/null; then
    sudo usermod -aG render "$WHATSON_USER"
fi

# 2. Directories
sudo mkdir -p /opt/whatson/releases /etc/whatson /var/lib/whatson
# Deploy user owns the release tree so pushes + symlink flips need no root
sudo chown -R "$DEPLOY_USER" /opt/whatson
# Service user owns its state dir
sudo chown "$WHATSON_USER" /var/lib/whatson
# ...and the config dir: the in-GUI channel builder writes channels.yaml
# there (atomic tmp+rename plus a .bak needs directory write permission)
sudo chown "$WHATSON_USER" /etc/whatson

# 3. Seed config ONLY if absent — never clobber a configured install
if [ ! -f /etc/whatson/channels.yaml ]; then
    sed 's|^\( *database_path:\).*|\1 "/var/lib/whatson/whatson.db"|' "$REPO_DIR/config/channels.yaml" \
        | sudo install -m 0644 /dev/stdin /etc/whatson/channels.yaml
    sudo chown "$WHATSON_USER" /etc/whatson/channels.yaml
    echo "    seeded /etc/whatson/channels.yaml (example — edit for your library)"
else
    echo "    /etc/whatson/channels.yaml exists — left UNTOUCHED"
fi

# 4. systemd units (templated with the service user). An installed unit
# that differs is saved first, and the mounts it waited for are carried
# into a drop-in, so a host's own mount points outlive every unit update.
STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
for unit in whatson.service whatson-index.service whatson-index.timer; do
    installed="$UNIT_DIR/$unit"
    TMP_UNIT="$(mktemp)"
    sed "s/^User=whatson$/User=$WHATSON_USER/" "$REPO_DIR/packaging/$unit" > "$TMP_UNIT"
    if [ -f "$installed" ] && cmp -s "$TMP_UNIT" "$installed"; then
        rm -f "$TMP_UNIT"
        echo "    $installed is current — left as is"
        continue
    fi
    if [ -f "$installed" ] && [ "${WHATSON_REPLACE_UNITS:-0}" != "1" ]; then
        # Settings this script cannot carry over stop the replacement:
        # an edited unit keeps running as its host set it.
        own="$(grep -vE '^[[:space:]]*(#|$)' "$installed" \
            | grep -vE '^(User|RequiresMountsFor)=' \
            | grep -vxFf "$TMP_UNIT" || true)"
        if [ -n "$own" ]; then
            rm -f "$TMP_UNIT"
            echo "    $installed has settings of its own that the new unit lacks:"
            printf '%s\n' "$own" | sed 's/^/        /'
            echo "    left as is. Move them into a drop-in under $installed.d/, or"
            echo "    re-run with WHATSON_REPLACE_UNITS=1 (the old unit is saved first)."
            continue
        fi
    fi
    if [ -f "$installed" ]; then
        sudo mkdir -p "$BACKUP_DIR"
        sudo cp -p "$installed" "$BACKUP_DIR/$unit.$STAMP"
        echo "    saved the previous unit as $BACKUP_DIR/$unit.$STAMP"
        prev_mounts="$(sed -n 's/^RequiresMountsFor=//p' "$installed" | paste -sd' ' -)"
        # Carry each mount the new unit and the existing drop-ins lack.
        missing=""
        for m in $prev_mounts; do
            grep -hs '^RequiresMountsFor=' "$TMP_UNIT" "$installed.d"/*.conf \
                | tr ' =' '\n\n' | grep -qxF -- "$m" || missing="$missing $m"
        done
        prev_mounts="${missing# }"
        dropin="$installed.d/10-local-mounts.conf"
        [ -e "$dropin" ] && dropin="$installed.d/11-carried-mounts.$STAMP.conf"
        if [ -n "$prev_mounts" ]; then
            TMP_DROPIN="$(mktemp)"
            {
                echo "# Mount points this host waits for, carried over from its previous"
                echo "# $unit by install.sh. Edit freely: install.sh never rewrites this file."
                echo "[Unit]"
                echo "RequiresMountsFor=$prev_mounts"
            } > "$TMP_DROPIN"
            sudo mkdir -p "$installed.d"
            sudo install -m 0644 "$TMP_DROPIN" "$dropin"
            rm -f "$TMP_DROPIN"
            echo "    kept this host's mounts ($prev_mounts) in $dropin"
        fi
    fi
    sudo install -m 0644 "$TMP_UNIT" "$installed"
    rm -f "$TMP_UNIT"
    echo "    installed $installed"
done
sudo systemctl daemon-reload
# The timer keeps the media index fresh (daily + shortly after boot).
sudo systemctl enable whatson-index.timer
echo "    enabled whatson-index.timer (daily media re-index)"

cat <<EOF

==> Done. Next:
    1. Edit /etc/whatson/channels.yaml for your library, then validate:
         /opt/whatson/current/whatson --config /etc/whatson/channels.yaml --check-config
       (after your first deploy)
    2. From your build machine:  packaging/deploy.sh
    3. Build the media index (scans media_sources — can take a while on a large
       library; runs as $WHATSON_USER, writes only the DB):
         sudo systemctl start whatson-index    # blocks until the scan finishes
    4. Enable at boot + start:   sudo systemctl enable --now whatson

The index DB persists in /var/lib/whatson, so restarts are fast; the timer
re-scans daily. NOTE: new media becomes visible to a RUNNING server after its
next schedule regeneration or a 'systemctl restart whatson'.

Config (/etc/whatson) and data (/var/lib/whatson) live outside the release
tree — deploy.sh and rollback.sh never touch them.

If your library is not under /media, name its mount points in a drop-in for
each service, so they wait for them (docs/DEPLOYMENT.md has the steps).
EOF
