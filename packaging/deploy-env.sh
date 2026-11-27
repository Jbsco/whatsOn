# shellcheck shell=bash
#
# whatsOn — where the server is. Sourced by deploy.sh and rollback.sh.
#
# Each setting comes from the environment, else from a local file, else
# from a generic default:
#   WHATSON_HOST   ssh target for the server (default: whatson-server)
#   WHATSON_BASE   remote install base (default: /opt/whatson)
#   KEEP_RELEASES  how many old releases to retain (default: 5)
#
# The local file holds this machine's own target as plain KEY=VALUE lines,
# so a checkout never has to name it:
#   ${XDG_CONFIG_HOME:-~/.config}/whatson/deploy.env
# WHATSON_DEPLOY_ENV points at another file. Only the three keys above are
# read from it; nothing in it is executed.

DEPLOY_ENV_FILE="${WHATSON_DEPLOY_ENV:-${XDG_CONFIG_HOME:-$HOME/.config}/whatson/deploy.env}"
if [ -f "$DEPLOY_ENV_FILE" ]; then
    while IFS='=' read -r _key _value || [ -n "$_key" ]; do
        _value="${_value%$'\r'}"
        case "$_key" in
            WHATSON_HOST | WHATSON_BASE | KEEP_RELEASES)
                [ -n "${!_key:-}" ] || printf -v "$_key" '%s' "$_value"
                ;;
        esac
    done < "$DEPLOY_ENV_FILE"
    unset _key _value
fi

HOST="${WHATSON_HOST:-whatson-server}"
BASE="${WHATSON_BASE:-/opt/whatson}"
KEEP="${KEEP_RELEASES:-5}"
