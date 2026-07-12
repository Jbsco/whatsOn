#!/usr/bin/env bash
#
# whatsOn — one-time server setup. Idempotent and CONFIG-SAFE:
# it never overwrites an existing /etc/whatson/channels.yaml.
#
# Run on the SERVER with sudo privileges available. After this, use
# deploy.sh (from the build machine) to push releases — no root needed
# for upgrades except the single `systemctl restart` deploy.sh performs.
#
# Env overrides:
#   WHATSON_USER   service account to create/use (default: whatson)
#   DEPLOY_USER    account that owns /opt/whatson for pushes (default: $SUDO_USER or current user)
set -euo pipefail

WHATSON_USER="${WHATSON_USER:-whatson}"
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

# 3. Seed config ONLY if absent — never clobber a configured install
if [ ! -f /etc/whatson/channels.yaml ]; then
    sudo install -m 0644 "$REPO_DIR/config/channels.yaml" /etc/whatson/channels.yaml
    sudo chown "$WHATSON_USER" /etc/whatson/channels.yaml
    echo "    seeded /etc/whatson/channels.yaml (example — edit for your library)"
else
    echo "    /etc/whatson/channels.yaml exists — left UNTOUCHED"
fi

# 4. systemd unit (templated with the chosen service user)
TMP_UNIT="$(mktemp)"
sed "s/^User=whatson$/User=$WHATSON_USER/" "$REPO_DIR/packaging/whatson.service" > "$TMP_UNIT"
sudo install -m 0644 "$TMP_UNIT" /etc/systemd/system/whatson.service
rm -f "$TMP_UNIT"
sudo systemctl daemon-reload
echo "    installed /etc/systemd/system/whatson.service"

cat <<EOF

==> Done. Next:
    1. Edit /etc/whatson/channels.yaml for your library, then validate:
         /opt/whatson/current/whatson --config /etc/whatson/channels.yaml --check-config
       (after your first deploy)
    2. From your build machine:  packaging/deploy.sh
    3. Enable at boot:           sudo systemctl enable --now whatson

Config (/etc/whatson) and data (/var/lib/whatson) live outside the release
tree — deploy.sh and rollback.sh never touch them.
EOF
