#!/bin/bash
# System packages for building and testing map2 on the GitHub ubuntu runners.

set -e

sudo apt-get update
sudo apt-get install -y libxkbcommon-dev libudev-dev libevdev-dev pkg-config autoconf automake libtool acl
