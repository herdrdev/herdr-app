//! Herdr's Linux renderer preference and the adapters from its latest surface probe.
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

type PciId = (u32, u32);

static PREFERRED: OnceLock<PciId> = OnceLock::new();
static AVAILABLE: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

fn parse_id(value: &str) -> Option<PciId> {
    let (vendor, device) = value.split_once(':')?;
    let vendor = u32::from_str_radix(vendor, 16).ok()?;
    let device = u32::from_str_radix(device, 16).ok()?;
    (vendor != 0 && device != 0).then_some((vendor, device))
}

/// Configure the initial preference before opening the first window.
pub fn set_preferred(value: Option<&str>) {
    if let Some(id) = value.and_then(parse_id) {
        let _ = PREFERRED.set(id);
    }
}

pub(crate) fn preferred() -> Option<PciId> {
    PREFERRED.get().copied()
}

pub(crate) fn record(adapters: impl Iterator<Item = (u32, u32, String)>) {
    *AVAILABLE.lock().unwrap() = choices(adapters);
}

fn choices(adapters: impl Iterator<Item = (u32, u32, String)>) -> BTreeMap<String, String> {
    let mut available = BTreeMap::new();
    for (vendor, device, name) in adapters {
        if vendor != 0 && device != 0 {
            available
                .entry(format!("{vendor:04x}:{device:04x}"))
                .or_insert(name);
        }
    }
    available
}

/// PCI identifiers and display names for the Settings picker.
pub fn available() -> BTreeMap<String, String> {
    AVAILABLE.lock().unwrap().clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_choices_deduplicate_backends_and_round_trip() {
        let devices = choices(
            [
                (0x8086, 0xa788, "Intel".into()),
                (0x8086, 0xa788, "Intel (GL)".into()),
                (0x10de, 0x27e0, "RTX".into()),
                (0, 0, "Unknown".into()),
            ]
            .into_iter(),
        );
        assert_eq!(devices.len(), 2);
        assert_eq!(devices["8086:a788"], "Intel");
        assert_eq!(devices["10de:27e0"], "RTX");
        assert_eq!(
            parse_id(devices.first_key_value().unwrap().0),
            Some((0x10de, 0x27e0))
        );
        assert_eq!(parse_id("unavailable"), None);
    }
}
