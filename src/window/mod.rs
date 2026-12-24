mod hyprland_window;
mod window_base;
mod wlr_window;
mod x11_window;

pub use window_base::{
    ActiveWindowInfo, Window, WindowBackend, WindowBackendHandle, WindowEventSink, set_window_backend,
};
