//! The uinput devices of this process's Writers.
//!
//! A Reader with a broad filter such as `{"kind": "keyboard"}` matches them as well. Grabbing them would take the
//! output away from the desktop and feed it back into the script, so Readers skip them unless the filter names one
//! (see [`crate::device::matcher::DeviceFilter::is_match_for_reading`]).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

struct OwnWriter {
    /// sysfs path of the input device, the parent of its event node
    sys_path: PathBuf,
    /// the name was copied from the device it clones, not given by the script
    cloned_name: bool,
}

static OWN: Mutex<Vec<OwnWriter>> = Mutex::new(Vec::new());

fn own() -> std::sync::MutexGuard<'static, Vec<OwnWriter>> {
    OWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Keeps a device registered until dropped.
pub struct Registration(PathBuf);

impl Drop for Registration {
    fn drop(&mut self) {
        own().retain(|w| w.sys_path != self.0);
    }
}

/// Creates a device with `create` and registers the sysfs path it returns. A Reader that learns of the device
/// meanwhile waits in [`find`] until it is registered.
pub fn register<T>(
    cloned_name: bool,
    create: impl FnOnce() -> anyhow::Result<(T, Option<PathBuf>)>,
) -> anyhow::Result<(T, Option<Registration>)> {
    let mut own = own();
    let (device, sys_path) = create()?;
    let registration = sys_path.map(|sys_path| {
        own.push(OwnWriter { sys_path: sys_path.clone(), cloned_name });
        Registration(sys_path)
    });
    Ok((device, registration))
}

/// Whether the event node `sys_path` belongs to a Writer of this process, and if so, whether its name was cloned.
pub fn find(sys_path: &Path) -> Option<bool> {
    own().iter().find(|w| sys_path.starts_with(&w.sys_path)).map(|w| w.cloned_name)
}
