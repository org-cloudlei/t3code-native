//! The saved microphone order (`speech/microphoneOrder.ts`, `browserMicrophones.ts`): voice input
//! records from the first entry that is connected, and System default always is.

use rodio::cpal;
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use serde_json::{Value, json};

/// `VoiceMicrophoneEntry`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Default,
    Device { device_id: String, label: String },
}

impl Entry {
    pub fn key(&self) -> String {
        match self {
            Entry::Default => "default".into(),
            Entry::Device { device_id, .. } => format!("device:{device_id}"),
        }
    }

    fn from_value(value: &Value) -> Option<Self> {
        match value.get("kind")?.as_str()? {
            "default" => Some(Entry::Default),
            "device" => Some(Entry::Device {
                device_id: value.get("deviceId")?.as_str()?.to_owned(),
                label: value.get("label").and_then(Value::as_str).unwrap_or_default().to_owned(),
            }),
            _ => None,
        }
    }

    pub fn to_value(&self) -> Value {
        match self {
            Entry::Default => json!({"kind": "default"}),
            Entry::Device { device_id, label } => {
                json!({"kind": "device", "deviceId": device_id, "label": label})
            }
        }
    }
}

/// An input device as cpal lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub device_id: String,
    pub label: String,
}

/// Ids that stand for the system default: none, and the hosts' own `default` aliases.
pub fn is_system_default(device_id: &str) -> bool {
    let device = device_id.split_once(':').map_or(device_id, |(_, device)| device);
    matches!(device, "" | "default" | "communications")
}

/// `microphoneOrder`: the saved order with exactly one System default row; an empty order starts
/// from the legacy single choice.
pub fn order(saved: &Value, legacy: &str) -> Vec<Entry> {
    let entries: Vec<Entry> = saved
        .as_array()
        .map(|list| list.iter().filter_map(Entry::from_value).collect())
        .unwrap_or_default();
    if entries.is_empty() {
        return if legacy.is_empty() {
            vec![Entry::Default]
        } else {
            vec![
                Entry::Device {
                    device_id: legacy.to_owned(),
                    label: String::new(),
                },
                Entry::Default,
            ]
        };
    }
    let mut keys = std::collections::HashSet::new();
    let mut order: Vec<Entry> = entries.into_iter().filter(|e| keys.insert(e.key())).collect();
    if !keys.contains("default") {
        order.push(Entry::Default);
    }
    order
}

pub fn to_value(order: &[Entry]) -> Value {
    Value::Array(order.iter().map(Entry::to_value).collect())
}

/// `rememberMicrophones`: labelled devices seen for the first time go right under System
/// default; known ones get their current label.
pub fn remember(order: &[Entry], devices: &[Device]) -> Option<Vec<Entry>> {
    let mut next: Option<Vec<Entry>> = None;
    let mut insert_at = order.iter().position(|e| *e == Entry::Default).map_or(0, |i| i + 1);
    for device in devices {
        if device.label.is_empty() || is_system_default(&device.device_id) {
            continue;
        }
        let current = next.as_deref().unwrap_or(order);
        let index = current.iter().position(
            |e| matches!(e, Entry::Device { device_id, .. } if *device_id == device.device_id),
        );
        if let Some(Entry::Device { label, .. }) = index.map(|i| &current[i])
            && *label == device.label
        {
            continue;
        }
        let list = next.get_or_insert_with(|| order.to_vec());
        let entry = Entry::Device {
            device_id: device.device_id.clone(),
            label: device.label.clone(),
        };
        match index {
            Some(index) => list[index] = entry,
            None => {
                list.insert(insert_at, entry);
                insert_at += 1;
            }
        }
    }
    next
}

/// `preferredMicrophone`: the first connected entry.
pub fn preferred(order: &[Entry], devices: &[Device]) -> Entry {
    if devices.iter().all(|d| d.device_id.is_empty()) {
        return order.first().cloned().unwrap_or(Entry::Default);
    }
    order
        .iter()
        .find(|entry| match entry {
            Entry::Default => true,
            Entry::Device { device_id, .. } => devices.iter().any(|d| d.device_id == *device_id),
        })
        .cloned()
        .unwrap_or(Entry::Default)
}

/// `preferredMicrophoneId`: empty for System default.
pub fn preferred_id(order: &[Entry], devices: &[Device]) -> String {
    match preferred(order, devices) {
        Entry::Device { device_id, .. } => device_id,
        Entry::Default => String::new(),
    }
}

/// `moveMicrophone`.
pub fn move_entry(order: &[Entry], key: &str, steps: isize) -> Option<Vec<Entry>> {
    let from = order.iter().position(|e| e.key() == key)?;
    let to = (from as isize + steps).clamp(0, order.len() as isize - 1) as usize;
    if from == to {
        return None;
    }
    let mut next = order.to_vec();
    let entry = next.remove(from);
    next.insert(to, entry);
    Some(next)
}

/// `preferMicrophone`: to the top, added when it is not listed.
pub fn prefer(order: &[Entry], entry: Entry) -> Vec<Entry> {
    let key = entry.key();
    let existing = order.iter().find(|e| e.key() == key).cloned().unwrap_or(entry);
    std::iter::once(existing)
        .chain(order.iter().filter(|e| e.key() != key).cloned())
        .collect()
}

/// `forgetMicrophone`: System default stays.
pub fn forget(order: &[Entry], key: &str) -> Vec<Entry> {
    if key == "default" {
        return order.to_vec();
    }
    order.iter().filter(|e| e.key() != key).cloned().collect()
}

/// The input devices, listed off the UI thread; `Err` when the audio host cannot list them.
pub fn list() -> async_channel::Receiver<Result<Vec<Device>, String>> {
    let (reply, result) = async_channel::bounded(1);
    let spawned = std::thread::Builder::new()
        .name("voice-devices".into())
        .spawn(move || {
            let host = cpal::default_host();
            let listed = host.input_devices().map_err(|e| e.to_string()).map(|devices| {
                devices
                    .enumerate()
                    .filter_map(|(index, device)| {
                        let id = device.id().ok()?;
                        if !chromium_lists_input(id.host().name(), id.id()) {
                            return None;
                        }
                        let device_id = id.to_string();
                        let label = device
                            .description()
                            .map(|d| d.name().to_owned())
                            .ok()
                            .filter(|name| !name.is_empty())
                            .unwrap_or_else(|| {
                                crate::i18n::t_with("Microphone {number}", &[("number", &crate::i18n::number(index + 1))])
                            });
                        Some(Device { device_id, label })
                    })
                    .collect()
            });
            let _ = reply.try_send(listed);
        });
    if spawned.is_err() {
        let (reply, result) = async_channel::bounded(1);
        let _ = reply.try_send(Err("Could not list microphones.".to_owned()));
        return result;
    }
    result
}

/// Chromium's `IsAlsaDeviceAvailable` for capture: ALSA's pseudo devices never show as
/// microphones.
fn chromium_lists_input(host: &str, id: &str) -> bool {
    const INVALID: [&str; 5] = ["default", "dmix", "null", "pulse", "surround"];
    !host.eq_ignore_ascii_case("alsa") || !INVALID.iter().any(|prefix| id.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alsa_pseudo_devices_are_not_microphones() {
        assert!(!chromium_lists_input("ALSA", "null"));
        assert!(!chromium_lists_input("ALSA", "default"));
        assert!(!chromium_lists_input("ALSA", "surround51"));
        assert!(chromium_lists_input("ALSA", "sysdefault:CARD=PCH"));
        assert!(chromium_lists_input("CoreAudio", "default"));
    }

    fn device(id: &str, label: &str) -> Device {
        Device {
            device_id: id.into(),
            label: label.into(),
        }
    }

    fn named(id: &str, label: &str) -> Entry {
        Entry::Device {
            device_id: id.into(),
            label: label.into(),
        }
    }

    #[test]
    fn the_order_keeps_one_system_default_and_seeds_from_the_legacy_choice() {
        assert_eq!(order(&json!([]), ""), vec![Entry::Default]);
        assert_eq!(order(&json!([]), "mic"), vec![named("mic", ""), Entry::Default]);
        let saved = json!([{"kind": "device", "deviceId": "a", "label": "A"}, {"kind": "device", "deviceId": "a", "label": "A"}]);
        assert_eq!(order(&saved, ""), vec![named("a", "A"), Entry::Default]);
    }

    #[test]
    fn new_microphones_go_under_system_default_and_labels_refresh() {
        let saved = vec![named("usb", "Old"), Entry::Default, named("desk", "Desk")];
        let next = remember(
            &saved,
            &[device("alsa:default", "Default"), device("usb", "USB"), device("new", "New"), device("new2", "New 2")],
        )
        .unwrap();
        assert_eq!(
            next,
            vec![named("usb", "USB"), Entry::Default, named("new", "New"), named("new2", "New 2"), named("desk", "Desk")]
        );
        assert!(remember(&next, &[device("usb", "USB")]).is_none());
    }

    #[test]
    fn recording_uses_the_first_connected_entry() {
        let saved = vec![named("usb", "USB"), Entry::Default];
        assert_eq!(preferred_id(&saved, &[device("other", "Other")]), "");
        assert_eq!(preferred_id(&saved, &[device("usb", "USB")]), "usb");
        assert_eq!(preferred(&saved, &[]), named("usb", "USB"));
    }

    #[test]
    fn entries_move_rise_and_are_forgotten() {
        let saved = vec![Entry::Default, named("a", "A"), named("b", "B")];
        assert_eq!(move_entry(&saved, "device:b", -1).unwrap(), vec![Entry::Default, named("b", "B"), named("a", "A")]);
        assert!(move_entry(&saved, "default", -1).is_none());
        assert_eq!(prefer(&saved, named("b", "")), vec![named("b", "B"), Entry::Default, named("a", "A")]);
        assert_eq!(forget(&saved, "device:a"), vec![Entry::Default, named("b", "B")]);
        assert_eq!(forget(&saved, "default"), saved);
        assert!(is_system_default("alsa:default"));
        assert!(!is_system_default("alsa:hw:CARD=PCH,DEV=0"));
    }
}
