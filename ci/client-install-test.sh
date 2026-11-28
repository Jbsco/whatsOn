#!/usr/bin/env bash
# ci/client-install-test.sh: install the Linux client as a user does (#287).
#
#   ci/client-install-test.sh <linux client archive>
#
# Renders the script that the server answers /install.sh with, for a local
# copy of the archive, and pipes it to sh with a scratch HOME. The script
# installs missing system libraries with the system's package manager, as it
# does for a user. The installed client then has to resolve every library,
# load the libxdo that came with it, and print its usage. The same holds for
# a client unpacked from the archive and run in place.
set -euo pipefail

archive="$(readlink -f "${1:?usage: client-install-test.sh <linux client archive>}")"
cd "$(dirname "$0")/.."

root="$(mktemp -d)"
trap 'rm -rf "$root"' EXIT
fail() { echo "FAIL  $*"; exit 1; }

# Checks one client binary: $1 is the binary, $2 the directory its libxdo
# has to come from.
starts() {
    local missing xdo
    missing="$(ldd "$1" | grep 'not found' || true)"
    [ -z "$missing" ] || fail "unresolved libraries of $1:"$'\n'"$missing"
    xdo="$(ldd "$1" | awk '$1 ~ /^libxdo\.so\./ {print $3}')"
    echo "      libxdo: $xdo"
    [ "$(dirname "$(readlink -f "$xdo")")" = "$(readlink -f "$2")" ] \
        || fail "$1 does not load libxdo from $2"
    "$1" --help > /dev/null || fail "$1 --help"
}

mkdir -p "$root/clients" "$root/home" "$root/unpacked"
cp "$archive" "$root/clients/"
sed -e "s|@SERVER@|file://$root|g" \
    -e "s|@FILE@|$(basename "$archive")|g" \
    -e "s|@VERSION@|test|g" \
    src/web/client-install.sh > "$root/install.sh"

echo "== install script, piped to sh"
HOME="$root/home" sh < "$root/install.sh" 2>&1 | tee "$root/install.log"
if grep -q '^WARNING: the installed binary does not run' "$root/install.log"; then
    fail "the install script warned that its client does not run"
fi
starts "$root/home/.local/bin/whatson-desktop" "$root/home/.local/lib/whatson-desktop"
echo "PASS  installed client starts"

echo "== archive unpacked and run in place"
tar xzf "$archive" -C "$root/unpacked"
starts "$root/unpacked/whatson-desktop" "$root/unpacked/lib"
echo "PASS  unpacked client starts"
