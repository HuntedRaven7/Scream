//! Audio device enumeration and hot-unplug monitoring abstractions.

use serde::{Deserialize, Serialize};

/// An input audio device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputDevice {
    /// Opaque platform identifier.
    pub id: String,
    /// Human-readable device name.
    pub name: String,
    /// Default sample rate, if known.
    pub sample_rate: Option<u32>,
    /// Whether the device is expected to be low quality (e.g. Bluetooth HFP).
    pub bluetooth_hfp: bool,
}

/// Notifications from the device monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceEvent {
    /// A device was connected or became the default.
    Added(InputDevice),
    /// A device disappeared.
    Removed(String),
    /// The default input device changed.
    DefaultChanged(Option<InputDevice>),
    /// Sample rate or format changed mid-stream.
    FormatChanged {
        /// Identifier of the affected device.
        device_id: String,
        /// New sample rate in Hz.
        sample_rate: u32,
    },
}

/// Abstraction over OS device monitoring.
pub trait DeviceMonitor: Send {
    /// Poll for the next device event without blocking.
    fn poll(&mut self) -> Option<DeviceEvent>;
    /// List currently available input devices.
    fn devices(&self) -> Vec<InputDevice>;
}

/// In-memory monitor for tests.
#[derive(Debug, Default)]
pub struct FakeDeviceMonitor {
    events: std::collections::VecDeque<DeviceEvent>,
    devices: Vec<InputDevice>,
}

impl FakeDeviceMonitor {
    /// Push a device event.
    pub fn push(&mut self, event: DeviceEvent) {
        self.events.push_back(event);
    }

    /// Set the device list.
    pub fn set_devices(&mut self, devices: Vec<InputDevice>) {
        self.devices = devices;
    }
}

impl DeviceMonitor for FakeDeviceMonitor {
    fn poll(&mut self) -> Option<DeviceEvent> {
        self.events.pop_front()
    }

    fn devices(&self) -> Vec<InputDevice> {
        self.devices.clone()
    }
}
