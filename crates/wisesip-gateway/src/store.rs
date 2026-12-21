//! The enrolled devices, as one JSON file in `state_dir`.
//!
//! The file holds each user's HA1 (so it is mode 0600) and the SHA-256 of each device's secret.
//! It never holds a password or a secret.

use std::{
    fs,
    io::{self, Write as _},
    os::unix::fs::OpenOptionsExt as _,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Apns,
    Fcm,
    Webhook,
}

/// One enrolled device. No `Debug`: it holds HA1.
#[derive(Clone, Serialize, Deserialize)]
pub struct Device {
    pub device_id: String,
    pub user: String,
    pub realm: String,
    pub ha1: String,
    pub platform: Platform,
    pub token: String,
    pub topic: Option<String>,
    pub sandbox: bool,
    /// Lower-case hex SHA-256 of the device's secret.
    pub secret_sha256: String,
    /// The PBX refused a refresh: the password was changed there.
    #[serde(default)]
    pub rejected: bool,
}

pub struct Store {
    path: PathBuf,
    devices: Vec<Device>,
}

impl Store {
    /// Open `state_dir/devices.json` (made if the directory is new; empty if the file is).
    pub fn open(state_dir: &Path) -> io::Result<Store> {
        fs::create_dir_all(state_dir)?;
        let path = state_dir.join("devices.json");
        let devices = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{}: {e}", path.display()),
                )
            })?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        Ok(Store { path, devices })
    }

    /// The device of `user` as the file on disk holds it now, if the file has one that the PBX
    /// has not rejected. The wake path reads it fresh: the enrolment writes it atomically.
    pub fn lookup(state_dir: &Path, user: &str) -> io::Result<Option<Device>> {
        let store = Store::open_existing(state_dir)?;
        Ok(store
            .devices
            .into_iter()
            .find(|d| d.user == user && !d.rejected))
    }

    /// Like [`open`](Store::open), but makes nothing: no file is no devices.
    fn open_existing(state_dir: &Path) -> io::Result<Store> {
        let path = state_dir.join("devices.json");
        let devices = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{}: {e}", path.display()),
                )
            })?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        Ok(Store { path, devices })
    }

    pub fn devices(&self) -> &[Device] {
        &self.devices
    }

    pub fn get(&self, device_id: &str) -> Option<&Device> {
        self.devices.iter().find(|d| d.device_id == device_id)
    }

    pub fn get_mut(&mut self, device_id: &str) -> Option<&mut Device> {
        self.devices.iter_mut().find(|d| d.device_id == device_id)
    }

    /// Add `device`; a device of the same user is replaced (one device per user) and returned.
    pub fn put(&mut self, device: Device) -> Option<Device> {
        let old = self
            .devices
            .iter()
            .position(|d| d.user == device.user)
            .map(|at| self.devices.remove(at));
        self.devices.push(device);
        old
    }

    pub fn remove(&mut self, device_id: &str) -> Option<Device> {
        let at = self.devices.iter().position(|d| d.device_id == device_id)?;
        Some(self.devices.remove(at))
    }

    /// Write the file: to a temporary file of mode 0600, then renamed over the old one.
    pub fn save(&self) -> io::Result<()> {
        let tmp = self.path.with_extension("json.tmp");
        let bytes = serde_json::to_vec(&self.devices).map_err(io::Error::other)?;
        // A leftover file would keep its mode: make it new.
        let _ = fs::remove_file(&tmp);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, &self.path)
    }
}
