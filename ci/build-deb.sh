#!/usr/bin/env bash
# usage: ./ci/build-deb.sh WHEEL [OUT_DIR]
#
# Repacks a wheel as python3-map2_VERSION_ARCH.deb. The wheel works with any CPython >= 3.10 (abi3) and bundles the
# libraries it needs, so one package fits every Debian (12+) and Ubuntu (22.04+) release.
set -euo pipefail

wheel=${1:?usage: build-deb.sh WHEEL [OUT_DIR]}
out=${2:-dist/deb}

IFS=- read -r _ version _ _ platform <<<"$(basename "$wheel" .whl)"
case $platform in
    *x86_64) arch=amd64 ;;
    *aarch64) arch=arm64 ;;
    *) echo "error: no Debian architecture for $platform" >&2; exit 1 ;;
esac

# a "~" makes 3.0.0~rc1 older than 3.0.0
deb_version=$(sed -E 's/(a|b|rc)[0-9]+$/~&/' <<<"$version")

root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
chmod 755 "$root"
site=$root/usr/lib/python3/dist-packages
mkdir -p "$site" "$root/DEBIAN" "$root/usr/share/doc/python3-map2" "$root/usr/lib/udev/rules.d" \
    "$root/usr/lib/modules-load.d"
python3 -I -m zipfile -e "$wheel" "$site"
find "$root" -type d -exec chmod 755 {} +
find "$root" -type f -exec chmod 644 {} +
cp "$site/map2-$version.dist-info/licenses/LICENSE" "$root/usr/share/doc/python3-map2/copyright"

# the same setup as in the installation guide: members of the input group can create virtual devices
cat >"$root/usr/lib/udev/rules.d/70-map2.rules" <<'EOF'
KERNEL=="uinput", SUBSYSTEM=="misc", MODE="0660", GROUP="input", OPTIONS+="static_node=uinput"
EOF
echo uinput >"$root/usr/lib/modules-load.d/map2.conf"

cat >"$root/DEBIAN/control" <<EOF
Package: python3-map2
Version: $deb_version
Architecture: $arch
Maintainer: shiro <shiro@usagi.io>
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: python3 (>= 3.10), libc6 (>= 2.34), libgcc-s1, xkb-data
Section: python
Priority: optional
Homepage: https://github.com/shiro/map2
Description: Linux input remapping library for Python
 Remap keyboards, mice, gamepads and other input devices with Python scripts.
 .
 This package lets members of the input group create virtual input devices.
EOF

cat >"$root/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = configure ]; then
    if command -v py3compile >/dev/null; then
        py3compile -p python3-map2 || true
    fi
    # apply the udev rule now; there is no udev in containers
    if [ -d /run/udev ]; then
        modprobe uinput || true
        udevadm control --reload-rules || true
        udevadm trigger --name-match=uinput || true
    fi
fi
EOF
cat >"$root/DEBIAN/prerm" <<'EOF'
#!/bin/sh
set -e
if command -v py3clean >/dev/null; then
    py3clean -p python3-map2 || true
fi
EOF
chmod 755 "$root/DEBIAN/postinst" "$root/DEBIAN/prerm"

mkdir -p "$out"
dpkg-deb --root-owner-group -Zxz --build "$root" "$out/python3-map2_${version}_${arch}.deb"
