#!/bin/bash
# System packages for building the wheels, in the manylinux_2_34 containers (AlmaLinux 9). Older ones
# have a libxkbcommon without functions map2 needs, and the wheel then builds but fails to import.
# libevdev is built from the submodule and linked statically.

set -e

yum install -y libxkbcommon-devel systemd-devel libatomic
