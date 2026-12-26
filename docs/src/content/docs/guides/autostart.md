---
title: Autostart
description: Start map2 scripts automatically with systemd, restart them on failure and read their logs.
sidebar:
  order: 16
---

Most people want their remapping script to run all the time, starting at login or at boot. On most
distributions systemd does that. This page shows two setups:

- a **user service** that runs as you, when you log in. Use it if your user is in the `input` group
  ([option 1 of the secure setup](/map2/guides/secure-setup/#option-1-your-user-in-the-input-group)).
  It is the only setup where [`map2.Window`](/map2/reference/window/) works, because it runs inside
  your desktop session.
- a **system service** that runs as a dedicated user from boot. Use it with
  [option 2](/map2/guides/secure-setup/#option-2-a-dedicated-user).

Set up permissions first (see [Running without root](/map2/guides/secure-setup/)); don't run
services as root.

## Make the script service-friendly

A script that ends with `map2.wait()` is ready to run as a service. `wait()` returns on `SIGTERM`,
which is what `systemctl stop` sends, and map2 then releases all keys and removes its virtual
devices. Two details make services more robust:

**Don't depend on the device being present at startup.** A Reader whose filter matches nothing
isn't an error. It opens the device as soon as it is plugged in (hotplug), and again after it was
unplugged and replugged. A Writer with `clone_from=reader` does need an open device, so give the
Writer explicit capabilities instead:

```python title="remap.py"
import logging
import map2

# send map2's messages (and callback errors) to stderr, which ends up in the journal
logging.basicConfig(level=logging.INFO, format="%(levelname)s %(name)s: %(message)s")

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")  # fine if it's not plugged in yet
mapper = map2.Mapper()
writer = map2.Writer(capabilities={"keys": True})            # doesn't need the device
map2.link([reader, mapper, writer])

reader.on_connect(lambda device: logging.info("using %s", device.name))
mapper.map("capslock", "{esc}")

map2.wait()
```

**Log to stderr.** map2 reports problems through Python's `logging` (logger `"map2"`), and errors
raised in your callbacks are logged there too (see [Handling errors](/map2/guides/errors/)). systemd stores a
service's stdout and stderr in the journal. If you also print, run Python unbuffered (`python -u`)
so the lines show up right away.

## A user service

Create `~/.config/systemd/user/map2.service`:

```ini title="~/.config/systemd/user/map2.service"
[Unit]
Description=map2 key remapping
PartOf=graphical-session.target
After=graphical-session.target

[Service]
ExecStart=/usr/bin/python -u %h/.config/map2/remap.py
Restart=on-failure
RestartSec=2s

[Install]
WantedBy=graphical-session.target
```

`%h` is your home directory. Use the Python that has map2 installed, e.g. a virtualenv's
`bin/python`.

`graphical-session.target` starts the service with your desktop session. Most desktops activate
it, but some window managers don't. If the service never starts, use `WantedBy=default.target`
instead (it then starts at login, also without a desktop).

Enable and start it:

```bash
systemctl --user daemon-reload
systemctl --user enable --now map2
```

For `map2.Window`, the service needs your desktop's environment variables (`DISPLAY`,
`HYPRLAND_INSTANCE_SIGNATURE` or `WAYLAND_DISPLAY`). Desktops that activate `graphical-session.target` usually import
them into the systemd user manager. If `Window()` raises `map2.BackendUnavailable` in the service but not
in a terminal, import them from your desktop's startup (in Hyprland, e.g.
`exec-once = systemctl --user import-environment HYPRLAND_INSTANCE_SIGNATURE DISPLAY WAYLAND_DISPLAY`)
and restart the service.

## A system service for a dedicated user

With a dedicated `map2` user, a system service in `/etc/systemd/system/map2.service` starts the
script at boot, before anyone logs in:

```ini title="/etc/systemd/system/map2.service"
[Unit]
Description=map2 key remapping
After=systemd-udevd.service

[Service]
User=map2
ExecStart=/home/map2/venv/bin/python -u /home/map2/remap.py
Restart=on-failure
RestartSec=2s

# hardening, see the secure setup guide
DevicePolicy=closed
DeviceAllow=char-input r
DeviceAllow=/dev/uinput rw
ProtectSystem=strict
ProtectHome=read-only
PrivateTmp=yes
NoNewPrivileges=yes
CapabilityBoundingSet=
RestrictAddressFamilies=AF_UNIX AF_NETLINK

[Install]
WantedBy=multi-user.target
```

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now map2
```

[Running without root](/map2/guides/secure-setup/#hardening-a-systemd-service) explains the
hardening options. This service has no access to your desktop session, so don't use `map2.Window`
in it.

## Restarting and stopping

`Restart=on-failure` restarts the script when it crashes or exits with a non-zero code, e.g. after
an unhandled exception. A script that exits normally (code 0, for example through `map2.exit()`)
stays stopped. Use `Restart=always` if it should always come back.

To make errors in callbacks stop the script so systemd restarts it, wait with
`map2.wait(raise_errors=True)`. It re-raises the first error, and the script exits with an
error code.

```bash
systemctl --user restart map2   # after editing the script
systemctl --user stop map2      # keys are released, virtual devices removed
systemctl --user status map2    # running? last log lines
```

Drop `--user` and add `sudo` for the system service.

## Reading the logs

```bash
journalctl --user -u map2 -f    # user service, follow new lines
journalctl -u map2 -b           # system service, since the last boot
```

If the service keeps restarting, the first lines of each run usually say why, for example a
`map2.DevicePermissionError` (see [Running without root](/map2/guides/secure-setup/)) or a typo in a
key name (`map2.ParseError`).

## See also

- [Running without root](/map2/guides/secure-setup/)
- [Running and stopping](/map2/guides/shutdown/)
- [Troubleshooting](/map2/troubleshooting/)
