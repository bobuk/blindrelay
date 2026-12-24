//! Paired devices and open pairing offers, as the daemon keeps them. The
//! daemon wiring implements [`DeviceStore`] on its database; [`MemoryDevices`]
//! is the in-memory one for tests and for a daemon without a database.

use std::collections::HashMap;
use std::sync::Mutex;

/// A paired device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub key: [u8; 32],
    pub name: String,
    /// What the device said it is when it paired: any word, `phone` when it said nothing.
    pub kind: String,
    pub revoked: bool,
}

/// A device that has just paired. The name and the kind come from the device: show them, but
/// decide what it may do by the offer, which the daemon made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDevice {
    pub key: [u8; 32],
    pub name: String,
    pub kind: String,
    /// The offer it paired with, see [`crate::daemon::Offer`].
    pub offer: String,
}

/// Where the daemon keeps devices and offers.
pub trait DeviceStore: Send + Sync + 'static {
    /// The paired, not revoked device with this key.
    fn active(&self, key: &[u8; 32]) -> Option<DeviceInfo>;
    /// Adds (or re-adds) a device after a pairing.
    fn add(&self, new: NewDevice) -> DeviceInfo;
    /// Revokes a device by id; false when it is unknown.
    fn revoke(&self, id: &str) -> bool;
    /// Keeps an offer until `expires` (Unix seconds).
    fn put_offer(&self, offer: &str, secret: [u8; 32], expires: u64);
    /// Takes an offer's secret once; `None` when unknown, used or expired.
    fn take_offer(&self, offer: &str, now: u64) -> Option<[u8; 32]>;
    /// Every device, revoked ones too.
    fn list(&self) -> Vec<DeviceInfo>;
}

/// Devices and offers in memory.
#[derive(Debug, Default)]
pub struct MemoryDevices {
    devices: Mutex<Vec<DeviceInfo>>,
    offers: Mutex<HashMap<String, ([u8; 32], u64)>>,
    /// The offer each device came with, by device id.
    came_with: Mutex<HashMap<String, String>>,
}

impl MemoryDevices {
    pub fn new() -> MemoryDevices {
        MemoryDevices::default()
    }

    /// The offer a device paired with.
    pub fn offer_of(&self, id: &str) -> Option<String> {
        self.came_with.lock().expect("offers lock").get(id).cloned()
    }
}

impl DeviceStore for MemoryDevices {
    fn active(&self, key: &[u8; 32]) -> Option<DeviceInfo> {
        let devices = self.devices.lock().expect("devices lock");
        devices
            .iter()
            .find(|d| &d.key == key && !d.revoked)
            .cloned()
    }

    fn add(&self, new: NewDevice) -> DeviceInfo {
        let mut devices = self.devices.lock().expect("devices lock");
        devices.retain(|d| d.key != new.key);
        let info = DeviceInfo {
            id: crate::keys::device_id(&new.key),
            key: new.key,
            name: new.name,
            kind: new.kind,
            revoked: false,
        };
        devices.push(info.clone());
        let mut came_with = self.came_with.lock().expect("offers lock");
        came_with.insert(info.id.clone(), new.offer);
        info
    }

    fn revoke(&self, id: &str) -> bool {
        let mut devices = self.devices.lock().expect("devices lock");
        match devices.iter_mut().find(|d| d.id == id) {
            Some(d) => {
                d.revoked = true;
                true
            }
            None => false,
        }
    }

    fn put_offer(&self, offer: &str, secret: [u8; 32], expires: u64) {
        let mut offers = self.offers.lock().expect("offers lock");
        offers.insert(offer.to_string(), (secret, expires));
    }

    fn take_offer(&self, offer: &str, now: u64) -> Option<[u8; 32]> {
        let mut offers = self.offers.lock().expect("offers lock");
        offers.retain(|_, (_, expires)| *expires >= now);
        offers.remove(offer).map(|(secret, _)| secret)
    }

    fn list(&self) -> Vec<DeviceInfo> {
        self.devices.lock().expect("devices lock").clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_offer_is_taken_once_and_expires() {
        let s = MemoryDevices::new();
        s.put_offer("a", [1; 32], 100);
        assert_eq!(s.take_offer("a", 50), Some([1; 32]));
        assert_eq!(s.take_offer("a", 50), None);
        s.put_offer("b", [2; 32], 100);
        assert_eq!(s.take_offer("b", 101), None);
    }

    #[test]
    fn a_revoked_device_is_not_active() {
        let s = MemoryDevices::new();
        let d = s.add(NewDevice {
            key: [3; 32],
            name: "Phone".into(),
            kind: "phone".into(),
            offer: "a".into(),
        });
        assert!(s.active(&[3; 32]).is_some());
        assert!(s.revoke(&d.id));
        assert!(s.active(&[3; 32]).is_none());
        assert!(!s.revoke("nope"));
    }
}
