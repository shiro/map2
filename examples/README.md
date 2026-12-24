# Examples

Every example is smoke-tested by `tests/python/test_examples.py` (using `map2.testing`'s fake devices).
Replace the `filter=` value with your own device: `python -c "import map2; print(map2.list_devices())"`.

- [hello world](hello_world.py)
  Creates a virtual keyboard and types "Hello world!"

- [a to b](a_to_b.py)
  Maps the 'a' key to 'b', and meta+q to 't'

- [chords](chords.py)
  Several keys pressed together trigger a mapping (or a function)

- [custom modifier](custom_modifier.py)
  Turns capslock into a modifier (capslock+a types 'b'); a tap still types capslock

- [multiple custom modifiers](multiple_custom_modifiers.py)
  Two chained custom modifiers

- [shift tab](shift_tab.py)
  Tab as a modifier with a fallback function for every key

- [text mapping](text_mapping.py)
  Hotstrings: typing a word replaces it (or calls a function)

- [WASD mouse control](wasd_mouse_control.py)
  Moves the mouse with the WASD keys

- [keyboard to controller](keyboard_to_controller.py)
  Turns the keyboard into a virtual gamepad

- [active window](active_window.py), [window focus/blur](window_focus_blur.py)
  React to the focused window changing (Hyprland, X11, Sway and other wlroots compositors)
