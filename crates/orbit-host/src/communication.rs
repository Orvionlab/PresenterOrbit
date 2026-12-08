//! Validation of saved and imported device records.

use serde::Deserialize;
use serde_json::Value;

fn validate(device: &Value) -> Result<(), String> {
    crate::communication_input_config::validate(device)?;
    if device["transport"] == "midi" {
        return validate_midi(device);
    }
    if device["transport"] == "serial" {
        return validate_serial(device);
    }
    if !matches!(device["transport"].as_str(), Some("tcp" | "udp")) {
        return Err("A supported TCP, UDP, serial, or MIDI transport is required.".into());
    }
    let address = device["address"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .ok_or("A device host address is required.")?;
    if address.trim() != address || address.chars().any(char::is_whitespace) {
        return Err("The device host address must not contain whitespace.".into());
    }
    if !device["port"]
        .as_u64()
        .is_some_and(|port| (1..=65535).contains(&port))
    {
        return Err("Communication device port must be between 1 and 65535.".into());
    }
    Ok(())
}

pub(crate) fn validate_configuration(device: &Value) -> Result<(), String> {
    if device["transport"] == "midi"
        && device.get("midi").is_none()
        && device.get("input").is_none()
    {
        return crate::communication_input_config::validate(device);
    }
    validate(device)
}

pub(crate) fn validate_changed(
    previous: Option<&Value>,
    next: Option<&Value>,
) -> Result<(), String> {
    let devices = next
        .and_then(Value::as_array)
        .ok_or("Communication devices must be an array.")?;
    let mut ids = std::collections::HashSet::new();
    for device in devices {
        let id = device["id"]
            .as_str()
            .filter(|id| !id.trim().is_empty())
            .ok_or("A device id is required.")?;
        if !ids.insert(id) {
            return Err("Device ids must be unique.".into());
        }
        let unchanged = previous
            .and_then(Value::as_array)
            .is_some_and(|entries| entries.iter().any(|entry| entry == device));
        if unchanged {
            continue;
        }
        if !device["title"]
            .as_str()
            .is_some_and(|title| !title.trim().is_empty())
        {
            return Err("A device name is required.".into());
        }
        validate_configuration(device)?;
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SerialSettings {
    path: String,
    baud_rate: u32,
    data_bits: u8,
    parity: String,
    stop_bits: u8,
    flow_control: String,
}

fn validate_serial(device: &Value) -> Result<(), String> {
    let settings: SerialSettings = serde_json::from_value(device["serial"].clone())
        .map_err(|error| format!("Invalid serial settings: {error}"))?;
    if settings.path.trim().is_empty() || settings.path.trim() != settings.path {
        return Err("A serial port path is required without surrounding whitespace.".into());
    }
    if !(1..=4_000_000).contains(&settings.baud_rate)
        || !(5..=8).contains(&settings.data_bits)
        || !matches!(settings.stop_bits, 1 | 2)
        || !matches!(settings.parity.as_str(), "none" | "odd" | "even")
        || !matches!(
            settings.flow_control.as_str(),
            "none" | "software" | "hardware"
        )
    {
        return Err(
            "Invalid serial baud rate, data bits, parity, stop bits, or flow control.".into(),
        );
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MidiPort {
    id: String,
    name: String,
}

fn validate_midi(device: &Value) -> Result<(), String> {
    if device.get("input").is_some() {
        return Err("MIDI output cannot be a receiving communication device.".into());
    }
    let port: MidiPort = serde_json::from_value(device["midi"].clone())
        .map_err(|_| "Select an explicit MIDI output destination.")?;
    if port.name.trim().is_empty() || port.name.trim() != port.name || port.id.trim() != port.id {
        return Err("The MIDI output destination identity is invalid.".into());
    }
    Ok(())
}
