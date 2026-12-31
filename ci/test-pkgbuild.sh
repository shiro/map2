#!/usr/bin/env bash
# usage: ./ci/test-pkgbuild.sh DIR
#
# Builds, installs and imports the AUR package, in an Arch Linux container as root. DIR has the PKGBUILD and the wheel;
# makepkg uses that one instead of downloading it, since the release doesn't exist yet.
set -euo pipefail

pacman -Syu --noconfirm --needed base-devel python python-installer xkeyboard-config >/dev/null
useradd -m builder
cp -r "$1" /tmp/package
chown -R builder /tmp/package
cd /tmp/package
su builder -c "makepkg --noconfirm"
pacman -U --noconfirm python-map2-[0-9]*.pkg.tar.*
cd /
python -m map2 --version
python -c 'import map2.testing, map2; map2.Mapper().map("^a", "b")'
