<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/shiro/map2/master/docs/src/assets/logo-dark.svg">
    <img src="https://raw.githubusercontent.com/shiro/map2/master/docs/src/assets/logo-light.svg" alt="map2 logo" width="128" height="128">
  </picture>
  <h1>map2</h1>
  <h3>Linux input remapping<br />Remap your keyboard, mouse, gamepad and more!</h3>

  [![GitHub](https://img.shields.io/badge/GitHub-code-blue?logo=github)](https://github.com/shiro/map2)
  [![MIT License](https://img.shields.io/github/license/shiro/map2?color=43A047&logo=linux&logoColor=white)](https://github.com/shiro/map2/blob/master/LICENSE)
  [![Discord](https://img.shields.io/discord/1178929723208896543?label=Discord&color=5E35B1&logo=discord&logoColor=ffffff)](https://discord.gg/brKgH43XQN)
  [![Build](https://img.shields.io/github/actions/workflow/status/shiro/map2/CI.yml?color=00897B&logo=github-actions&logoColor=white)](https://github.com/shiro/map2/actions/workflows/CI.yml)
  [![Donate](https://img.shields.io/badge/Ko--Fi-donate-orange?logo=ko-fi&color=E53935)](https://ko-fi.com/C0C3RTCCI)
</div>

Remap keyboards, mice, gamepads and a bunch of other input devices on Linux using Python.

- Works with keyboards, mice, gamepads, pedals and most other input devices
- Key combos, layers, custom modifiers, dual-role keys, chords, hotstrings and per-application mappings
- Keys don't get stuck when mappings change, a device is unplugged or the script exits
- Devices can be unplugged and plugged back in while the script runs
- Written in Rust, so Python only runs when one of your callbacks is called
- You can test your scripts with fake devices, using `map2.testing`

Visit the [official documentation](https://shiro.github.io/map2/) for guides, examples and the full API.
Coming from map2 2.x? See [Upgrading from 2.x](https://shiro.github.io/map2/upgrading/from-2x/).

---

<div align="center">
    <b>If map2 is useful to you, consider supporting it</b>
    <br/>
    <br/>
    <a href='https://ko-fi.com/C0C3RTCCI' target='_blank'><img height='36' style='border:0px;height:36px;' src='https://storage.ko-fi.com/cdn/kofi3.png?v=3' border='0' alt='Buy Me a Coffee at ko-fi.com' /></a>
</div>

## Install

```bash
pip install map2   # Python 3.10 or newer
```

3.0 is a release candidate: until it is released, use `pip install map2==3.0.0rc1`.

There are also packages for Arch Linux (AUR), Debian, Ubuntu and Nix.
[Installation](https://shiro.github.io/map2/getting-started/installation/) covers those and the
permissions map2 needs. After that, write
[your first script](https://shiro.github.io/map2/getting-started/first-script/).

## Example

```python
import map2

# readers grab input devices and forward their events
reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
# mappers change events, and you can chain several of them
mapper = map2.Mapper()
# writers create a virtual device that the desktop reads from
writer = map2.Writer(clone_from=reader)
# links decide where events go
map2.link([reader, mapper, writer])

# capslock acts as escape
mapper.map("capslock", "{esc}")

# map the "a" key to "B"
mapper.map("a", "B")

# ctrl+alt+u acts as meta+shift+w
mapper.map_key("^!u", "#+w")

# key sequences are also supported
mapper.map("s", "hello world!")

# map a key to a function to decide in Python
# (called on every key state: "down", "repeat" and "up")
def custom_function(key, state):
  if state != "down":
    return None  # emit nothing for repeat/up

  print("called custom function")
  # custom conditions and complex sequences
  return "{ctrl down}a{ctrl up}"

mapper.map("d", custom_function)

# run until Ctrl+C; held keys are released and devices ungrabbed on exit
map2.wait()
```

## Build from source

To build from source, make sure Python and Rust are installed.

```bash
# create a python virtual environment
python -m venv .env
source .env/bin/activate
pip install maturin

# build the library
maturin develop
```

While the virtual environment is active, scripts you run from this terminal use the version you
built.

`./test.sh` runs the Rust tests and the pytest suite (including every example in the docs) against
in-memory devices; no real input devices are touched. On NixOS, run it inside `nix-shell`.


## Contributing

Found a bug, have an idea or want to help? Look through the
[issues](https://github.com/shiro/map2/issues) and open one if yours isn't there yet, or ask on
[Discord](https://discord.gg/brKgH43XQN).

## License

MIT

## Authors

- shiro <shiro@usagi.io>
