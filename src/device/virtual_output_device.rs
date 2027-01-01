//! Real output backend: uinput (through libevdev).

use std::io;

use evdev_rs::{UInputDevice, UninitDevice};

use crate::device::backend::{OutputBackend, OutputDevice};
use crate::device::own_writers;
use crate::device::virt_device::{self, DeviceCapabilities, DeviceIds};
use crate::*;

pub struct VirtualOutputDevice {
    // dropped first: the device is gone before its registration
    output_device: UInputDevice,
    _registration: Option<own_writers::Registration>,
}

impl OutputDevice for VirtualOutputDevice {
    fn write(&mut self, ev: &EvdevInputEvent) -> io::Result<()> {
        self.output_device.write_event(ev)
    }
}

#[derive(Debug, Clone)]
pub enum DeviceInitPolicy {
    NewDevice(String, DeviceCapabilities, DeviceIds),
    CloneExistingDevice { fd_path: String, name: Option<String>, ids: DeviceIds },
}

pub struct UinputBackend;

impl OutputBackend for UinputBackend {
    fn create(&self, policy: &DeviceInitPolicy) -> anyhow::Result<Box<dyn OutputDevice>> {
        Ok(Box::new(init_virtual_output_device(policy)?))
    }
}

pub fn init_virtual_output_device(init_policy: &DeviceInitPolicy) -> Result<VirtualOutputDevice> {
    let mut new_device = UninitDevice::new()
        .ok_or(anyhow!("failed to instantiate udev device: libevdev didn't return a device"))?
        .unstable_force_init();

    let ids = match init_policy {
        DeviceInitPolicy::NewDevice(name, capabilities, ids) => {
            virt_device::init_virtual_device(&mut new_device, name, capabilities)
                .map_err(|err| anyhow!("failed to instantiate udev device: {}", err))?;
            ids
        }
        DeviceInitPolicy::CloneExistingDevice { name, fd_path, ids } => {
            virt_device::clone_virtual_device(&mut new_device, fd_path, name.as_deref())
                .map_err(|err| err.context("failed to clone the existing device"))?;
            ids
        }
    };
    virt_device::set_device_ids(&mut new_device, ids)?;

    let cloned_name = matches!(init_policy, DeviceInitPolicy::CloneExistingDevice { name: None, .. });
    let (output_device, _registration) = own_writers::register(cloned_name, || {
        // keep the io::Error as the root cause: it decides the map2.DeviceError subclass
        let device = UInputDevice::create_from_device(&new_device).map_err(|err| {
            let msg = if err.kind() == io::ErrorKind::NotFound {
                "failed to create a virtual device: /dev/uinput is missing (load the module: `modprobe uinput`)"
            } else {
                "failed to create a virtual device through /dev/uinput"
            };
            anyhow::Error::new(err).context(msg)
        })?;
        let sys_path = device.syspath().map(std::path::PathBuf::from);
        Ok((device, sys_path))
    })?;

    Ok(VirtualOutputDevice { output_device, _registration })
}
