#!/usr/bin/env bash
#
# whatsOn — update a clone of the AUR package to a release.
#
#   packaging/aur.sh <package clone> <version, no leading v> \
#       <sha256 server tarball> <sha256 linux client> <sha256 windows client> [--push]
#
# Copies packaging/aur/ into the clone, sets pkgver, pkgrel and sha256sums,
# writes .SRCINFO again, builds the package from the release to check it,
# and commits. With --push the commit goes to the clone's origin. Runs as a
# user that may run makepkg, not root. AUR_SRCDEST names a directory of
# already downloaded sources, for a build with no network.
set -euo pipefail

usage="usage: aur.sh <package clone> <version> <sha256 server> <sha256 linux client> <sha256 windows client> [--push]"
dir="${1:?$usage}" version="${2:?$usage}" server="${3:?$usage}" linux="${4:?$usage}" windows="${5:?$usage}" push="${6:-}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
for sum in "$server" "$linux" "$windows"; do
    [[ "$sum" =~ ^[0-9a-f]{64}$ ]] || { echo "aur.sh: not a sha256: $sum"; exit 2; }
done

cd "$dir"
previous_version="$(sed -n 's/^pkgver=//p' PKGBUILD 2>/dev/null || true)"
previous_release="$(sed -n 's/^pkgrel=//p' PKGBUILD 2>/dev/null || true)"
cp "$here/aur/PKGBUILD" "$here/aur/whatson.sysusers" "$here/aur/whatson.tmpfiles" "$here/aur/whatson-bin.install" .
name="$(sed -n 's/^pkgname=//p' PKGBUILD)"
sysusers="$(sha256sum whatson.sysusers | cut -d' ' -f1)"
tmpfiles="$(sha256sum whatson.tmpfiles | cut -d' ' -f1)"
sums="sha256sums=('$server' '$linux' '$windows' '$sysusers' '$tmpfiles')"

write() { # <pkgrel>
    sed -i -e "s/^pkgver=.*/pkgver=$version/" -e "s/^pkgrel=.*/pkgrel=$1/" -e "s/^sha256sums=(.*)$/$sums/" PKGBUILD
    grep -qxF "$sums" PKGBUILD
    makepkg --printsrcinfo > .SRCINFO
}

# Same version as before: keep its pkgrel, and raise it only if the
# packaging itself changed. A new version starts at 1 again.
release=1
if [ "$previous_version" = "$version" ] && [ -n "$previous_release" ]; then
    write "$previous_release"
    if [ -z "$(git status --porcelain)" ]; then
        echo "aur.sh: $name $version-$previous_release is already packaged"
        exit 0
    fi
    release="$((previous_release + 1))"
fi
write "$release"

work="$(mktemp -d -p "${TMPDIR:-/var/tmp}")"
trap 'rm -rf "$work"' EXIT
if ! BUILDDIR="$work/build" SRCDEST="${AUR_SRCDEST:-$work/src}" PKGDEST="$work/out" \
    makepkg -f --nodeps --noconfirm > "$work/makepkg.log" 2>&1; then
    cat "$work/makepkg.log"
    exit 1
fi
[ -z "${AUR_KEEP_PACKAGE:-}" ] || cp "$work"/out/*.pkg.tar.* "$AUR_KEEP_PACKAGE/"

git add PKGBUILD .SRCINFO whatson.sysusers whatson.tmpfiles whatson-bin.install
git commit -q -m "Update $name to $version-$release"
echo "aur.sh: $name $version-$release built and committed"
if [ "$push" = --push ]; then
    git push -q origin HEAD:master
    echo "aur.sh: pushed"
fi
