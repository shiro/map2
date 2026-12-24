//! Real output backend: uinput (through libevdev).

use std::io;

use evdev_rs::{UInputDevice, UninitDevice};

use crate::device::backend::{OutputBackend, OutputDevice};
use crate::device::virt_device::{self, DeviceCapabilities};
use crate::*;

pub struct VirtualOutputDevice {
    output_device: UInputDevice,
}

impl OutputDevice for VirtualOutputDevice {
    fn write(&mut self, ev: &EvdevInputEvent) -> io::Result<()> {
        self.output_device.write_event(ev)
    }
}

#[derive(Debug, Clone)]
pub enum DeviceInitPolicy {
    NewDevice(String, DeviceCapabilities),
    CloneExistingDevice { fd_path: String, name: Option<String> },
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

    match init_policy {
        DeviceInitPolicy::NewDevice(name, capabilities) => {
            virt_device::init_virtual_device(&mut new_device, name, capabilities)
                .map_err(|err| anyhow!("failed to instantiate udev device: {}", err))?;
        }
        DeviceInitPolicy::CloneExistingDevice { name, fd_path } => {
            virt_device::clone_virtual_device(&mut new_device, fd_path, name.as_deref())
                .map_err(|err| err.context("failed to clone the existing device"))?;
        }
    }

    // keep the io::Error as the root cause: it decides the map2.DeviceError subclass
    let output_device = UInputDevice::create_from_device(&new_device).map_err(|err| {
        let msg = if err.kind() == io::ErrorKind::NotFound {
            "failed to create a virtual device: /dev/uinput is missing (load the module: `modprobe uinput`)"
        } else {
            "failed to create a virtual device through /dev/uinput"
        };
        anyhow::Error::new(err).context(msg)
    })?;

    Ok(VirtualOutputDevice { output_device })
}
