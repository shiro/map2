#!/usr/bin/env bash
# usage: ./ci/aur-revision.sh VERSION [--allow-unchanged]
#
# Writes dist/aur/PKGBUILD for the released wheels in ./wheels, with the next pkgrel: one more than on the AUR if that
# has the same version, else 1. Fails if nothing but the pkgrel would change.
set -euo pipefail
cd "$(dirname "$0")/.."

version=$1
allow_unchanged=${2:-}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
git clone -q --depth 1 https://aur.archlinux.org/python-map2.git "$tmp/aur"
published=$tmp/aur/PKGBUILD
pkgver=$(sed -n 's/^pkgver=//p' "$published")
pkgrel=$(sed -n 's/^pkgrel=//p' "$published")
echo "on the AUR: $pkgver-$pkgrel"

if [ "$pkgver" = "$version" ]; then
    next=$((pkgrel + 1))
elif [ "$(printf '%s\n' "$pkgver" "$version" | sort -V | tail -n 1)" = "$version" ]; then
    next=1
else
    echo "::error::the AUR has $pkgver, which is newer than $version" >&2
    exit 1
fi

./ci/generate-pkgbuild.py "$version" "$next"
echo "new: $version-$next"
if diff -u -I '^pkgrel=' "$published" dist/aur/PKGBUILD && [ "$allow_unchanged" != --allow-unchanged ]; then
    echo "::error::the package on the AUR is already up to date" >&2
    exit 1
fi
