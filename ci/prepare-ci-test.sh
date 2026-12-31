#!/bin/bash
# System packages for building and testing map2 on the GitHub ubuntu runners (xvfb: the X11 window tests).

set -e

sudo apt-get update
sudo apt-get install -y libxkbcommon-dev libudev-dev libevdev-dev pkg-config autoconf automake libtool acl xvfb

# Install the toolchain of rust-toolchain.toml once, before cargo and maturin do it in the background. A failed
# installation can leave files behind that break the next one, so start over then.
rustup toolchain install || {
    rustup toolchain uninstall "$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)"
    rustup toolchain install
}
