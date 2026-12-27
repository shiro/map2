//! Desktop platform detection, from environment variables only.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Hyprland,
    X11,
    /// Another Wayland compositor (map2.Window tries the wlr foreign-toplevel protocol).
    Wayland,
    Unknown,
}

fn env_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

pub fn get_platform() -> Platform {
    if env_set("HYPRLAND_INSTANCE_SIGNATURE") {
        return Platform::Hyprland;
    }
    // under a Wayland compositor DISPLAY usually points at XWayland, which only sees X11 apps
    let x11_session = std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v == "x11");
    if env_set("DISPLAY") && (!env_set("WAYLAND_DISPLAY") || x11_session) {
        return Platform::X11;
    }
    if env_set("WAYLAND_DISPLAY") {
        return Platform::Wayland;
    }
    Platform::Unknown
}

/// A short description of the current session, for error messages.
pub fn describe_session() -> String {
    let get = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let mut parts = vec![];
    if let Some(v) = get("XDG_CURRENT_DESKTOP") {
        parts.push(format!("XDG_CURRENT_DESKTOP={v}"));
    }
    if let Some(v) = get("XDG_SESSION_TYPE") {
        parts.push(format!("XDG_SESSION_TYPE={v}"));
    }
    if let Some(v) = get("WAYLAND_DISPLAY") {
        parts.push(format!("WAYLAND_DISPLAY={v}"));
    }
    if let Some(v) = get("DISPLAY") {
        parts.push(format!("DISPLAY={v}"));
    }
    if parts.is_empty() { "no desktop session detected".to_string() } else { parts.join(", ") }
}

/// `$XDG_RUNTIME_DIR`, falling back to `/run/user/<uid>`.
pub fn runtime_dir() -> std::path::PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        Some(dir) => dir.into(),
        None => format!("/run/user/{}", unsafe { libc::getuid() }).into(),
    }
}

/// An eventfd used to wake a thread blocked in `poll()` (e.g. for shutdown). Closed on drop;
/// share it with `Arc` so the fd outlives every user.
pub struct EventFd(std::os::fd::OwnedFd);

impl EventFd {
    pub fn new() -> std::io::Result<Self> {
        use std::os::fd::FromRawFd;
        let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(EventFd(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) }))
    }

    pub fn raw(&self) -> std::os::fd::RawFd {
        use std::os::fd::AsRawFd;
        self.0.as_raw_fd()
    }

    /// Waits at most `timeout` for a signal.
    pub fn wait(&self, timeout: std::time::Duration) {
        let mut fd = libc::pollfd { fd: self.raw(), events: libc::POLLIN, revents: 0 };
        unsafe { libc::poll(&mut fd, 1, timeout.as_millis() as libc::c_int) };
    }
    pub fn signal(&self) {
        let one: u64 = 1;
        unsafe {
            libc::write(self.raw(), &one as *const u64 as *const libc::c_void, 8);
        }
    }
}
