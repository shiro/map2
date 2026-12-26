---
title: Running without root
description: Give map2 access to input devices and /dev/uinput without running scripts as root.
sidebar:
  order: 15
---

map2 needs two kinds of access:

- **read** access to the input devices it remaps (`/dev/input/event*`), to read and grab them,
- **write** access to `/dev/uinput`, to create virtual devices ([Writers](/map2/reference/writer/)).

Running scripts as root gives them that, but it also gives them everything else: a bug or a
malicious script can read your files or change your system. Anything that can read input devices
can also log every key you type, passwords included. So choose who gets that access carefully.

This page shows two setups. Both need root once, for the setup itself.

| Setup | Effort | Who can read your keystrokes |
| --- | --- | --- |
| [Your user in the `input` group](#option-1-your-user-in-the-input-group) | low | every program you run |
| [A dedicated `map2` user](#option-2-a-dedicated-user) | medium | only scripts run as that user |

A missing permission raises [`map2.DevicePermissionError`](/map2/guides/errors/) (a `PermissionError`),
both when a Reader opens a device and when a Writer creates one. A missing `/dev/uinput` raises
`map2.DeviceNotFound`.

## Make sure uinput is loaded

`/dev/uinput` only exists when the `uinput` kernel module is loaded. If a Writer fails with
"/dev/uinput is missing", load it now and on every boot:

```bash
sudo modprobe uinput
echo uinput | sudo tee /etc/modules-load.d/uinput.conf
```

## Option 1: your user in the `input` group

On most distributions the input devices belong to the `input` group and are readable by it. Add
yourself to that group:

```bash
sudo usermod -aG input "$USER"
```

`/dev/uinput` usually belongs to root only. Let the `input` group write to it with a udev rule in
`/etc/udev/rules.d/99-map2.rules`:

```text title="/etc/udev/rules.d/99-map2.rules"
# let the 'input' group create virtual input devices
KERNEL=="uinput", SUBSYSTEM=="misc", MODE="0660", GROUP="input", OPTIONS+="static_node=uinput"
```

Apply the rule and log out and back in, so the new group membership takes effect:

```bash
sudo udevadm control --reload-rules
sudo udevadm trigger
```

Check it with `ls -l /dev/uinput` (it should show group `input` and `crw-rw----`) and `id` (it
should list `input`). Your scripts now run without `sudo`.

:::caution
Every program running as your user can now read all input devices, including a keylogger in some
browser extension or downloaded tool. If that matters to you, use a dedicated user instead.
:::

## Option 2: a dedicated user

Here a separate system user, `map2`, owns the scripts and is the only account that can read the
input devices. Your normal account can't read keystrokes, and it can't change the scripts that run
with that access.

Create the user and give it its own group:

```bash
# a system user with a home directory and no login password
sudo useradd --system --create-home --shell /usr/sbin/nologin map2
```

Give the `map2` group access with udev rules. Read access (`0640`) to input devices is enough:
map2 opens them read-only, and grabbing works on a read-only handle. Never use `0644` or `0666`,
which would let every local program read your keystrokes.

```text title="/etc/udev/rules.d/99-map2.rules"
# let the 'map2' group create virtual input devices
KERNEL=="uinput", SUBSYSTEM=="misc", MODE="0660", GROUP="map2", OPTIONS+="static_node=uinput"

# let the 'map2' group read the devices it remaps (adjust the match to your devices)
KERNEL=="event*", SUBSYSTEM=="input", ATTRS{name}=="My Keyboard", MODE="0640", GROUP="map2"
```

Match on whatever identifies your devices. `udevadm info --attribute-walk /dev/input/eventN` shows
the attributes you can use (`ATTRS{name}`, `ATTRS{id/vendor}`, `ATTRS{id/product}`, ...). The
[Arch wiki page on udev](https://wiki.archlinux.org/title/Udev) explains the rule syntax. To give it
all input devices instead, match `KERNEL=="event*", SUBSYSTEM=="input"` and nothing else.

Apply the rules:

```bash
sudo udevadm control --reload-rules
sudo udevadm trigger
```

Move your script into the `map2` user's home and make it readable only by that user:

```bash
sudo install -o map2 -g map2 -m 0700 my-script.py /home/map2/my-script.py
```

map2 itself must be installed where the `map2` user finds it, e.g. a virtualenv in its home:

```bash
sudo -u map2 python -m venv /home/map2/venv
sudo -u map2 /home/map2/venv/bin/pip install map2
```

Run the script as that user:

```bash
sudo -u map2 /home/map2/venv/bin/python /home/map2/my-script.py
```

To start it automatically, use a system service: see
[Autostart](/map2/guides/autostart/#a-system-service-for-a-dedicated-user).

:::note[Window needs your desktop session]
[`map2.Window`](/map2/reference/window/) talks to your desktop (the Hyprland socket, the X11
display or the Wayland socket). They belong to your login user, so a script running as `map2` usually can't use it and gets
`map2.BackendUnavailable`. If you need per-application mappings, run the script as your own user
(option 1).
:::

## Hardening a systemd service

If the script runs as a systemd service, systemd can restrict it further. These settings work
with map2:

```ini
[Service]
User=map2
# devices: read the input devices, write uinput, nothing else
DevicePolicy=closed
DeviceAllow=char-input r
DeviceAllow=/dev/uinput rw
# filesystem
ProtectSystem=strict
ProtectHome=read-only
PrivateTmp=yes
# privileges
NoNewPrivileges=yes
CapabilityBoundingSet=
RestrictSUIDSGID=yes
LockPersonality=yes
ProtectKernelTunables=yes
ProtectControlGroups=yes
# hotplug needs udev's netlink socket
RestrictAddressFamilies=AF_UNIX AF_NETLINK
```

Don't set `PrivateDevices=yes` (it hides `/dev/input`) or `PrivateNetwork=yes` (it cuts map2 off
from udev events, so hotplugged devices are never noticed). `systemd-analyze security map2.service`
rates the result.

## See also

- [Autostart](/map2/guides/autostart/)
- [Choosing devices](/map2/guides/devices/)
- [Troubleshooting](/map2/troubleshooting/)
