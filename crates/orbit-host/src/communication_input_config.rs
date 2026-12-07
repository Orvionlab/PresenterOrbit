use serde_json::Value;
use std::net::Ipv4Addr;

pub(crate) fn validate(device: &Value) -> Result<(), String> {
    let Some(input) = device.get("input") else {
        return Ok(());
    };
    let input = input
        .as_object()
        .ok_or("Communication input must be an object.")?;
    let protocol = input
        .get("protocol")
        .and_then(Value::as_str)
        .ok_or("An input protocol is required.")?;
    if protocol == "artnet" {
        return validate_artnet(device);
    }
    if !matches!(protocol, "rosstalk" | "sony-bvw" | "vdcp" | "amp") {
        return Err("Unsupported communication input protocol.".into());
    }
    if protocol == "rosstalk" {
        if device["transport"] != "tcp" || input.len() != 1 {
            return Err("RossTalk input requires TCP and no deck parameters.".into());
        }
    } else {
        if protocol == "amp" && device["transport"] != "tcp" {
            return Err("AMP input requires TCP.".into());
        }
        if input.keys().any(|key| {
            !matches!(
                key.as_str(),
                "protocol"
                    | "frameRate"
                    | "dropFrame"
                    | "mediaLibraryId"
                    | "shortNames"
                    | "virtualPortId"
                    | "unitAddress"
            )
        }) {
            return Err("Unknown deck input parameter.".into());
        }
        if protocol == "vdcp" {
            if !device["input"]["virtualPortId"]
                .as_u64()
                .is_some_and(|port| (1..=127).contains(&port))
                || !device["input"]["unitAddress"]
                    .as_u64()
                    .is_some_and(|unit| unit <= 15)
            {
                return Err(
                    "VDCP requires an output port from 1 to 127 and a unit address from 0 to 15."
                        .into(),
                );
            }
        } else if input.contains_key("virtualPortId") || input.contains_key("unitAddress") {
            return Err("VDCP addressing is not valid for this input protocol.".into());
        }
        let rate = &device["input"]["frameRate"];
        let numerator = rate["numerator"]
            .as_u64()
            .ok_or("An explicit frame rate is required.")?;
        let denominator = rate["denominator"]
            .as_u64()
            .ok_or("An explicit frame rate denominator is required.")?;
        if !matches!((numerator, denominator), (25, 1) | (30, 1) | (30000, 1001))
            || rate.as_object().is_none_or(|rate| rate.len() != 2)
        {
            return Err("Supported deck rates are 25, 30 and 30000/1001 fps.".into());
        }
        let drop = device["input"]["dropFrame"]
            .as_bool()
            .ok_or("An explicit drop-frame mode is required.")?;
        if drop && (numerator, denominator) != (30000, 1001) {
            return Err("Drop frame requires 30000/1001 fps.".into());
        }
        if matches!(protocol, "vdcp" | "amp") {
            if !device["input"]["mediaLibraryId"].is_string()
                || !device["input"]["shortNames"].is_boolean()
            {
                return Err(
                    "Media-deck input requires a media bin and an explicit short-name mode.".into(),
                );
            }
        } else if input.contains_key("mediaLibraryId") || input.contains_key("shortNames") {
            return Err("Sony BVW controls the live clip without a media catalog.".into());
        }
    }
    Ok(())
}

fn validate_artnet(device: &Value) -> Result<(), String> {
    let input = device["input"]
        .as_object()
        .ok_or("Art-Net input must be an object.")?;
    let field = if input.contains_key("baseAddress") {
        "baseAddress"
    } else {
        "controlChannel"
    };
    if input.len() != if input.contains_key("oemCode") { 5 } else { 4 }
        || input.keys().any(|key| {
            !matches!(
                key.as_str(),
                "protocol" | "universe" | "autoReconnect" | "oemCode"
            ) && key != field
        })
        || !input.get("autoReconnect").is_some_and(Value::is_boolean)
        || input
            .get("oemCode")
            .is_some_and(|value| !value.as_u64().is_some_and(|code| code <= 65535))
        || device["transport"] != "udp"
        || device["port"] != 6454
        || device["address"]
            .as_str()
            .and_then(|address| address.parse::<Ipv4Addr>().ok())
            .is_none()
        || !input
            .get("universe")
            .and_then(Value::as_u64)
            .is_some_and(|value| value <= 32767)
        || !input
            .get(field)
            .and_then(Value::as_u64)
            .is_some_and(|value| {
                (1..=if field == "baseAddress" { 496 } else { 512 }).contains(&value)
            })
    {
        return Err("Art-Net requires UDP port 6454, a local IPv4 address, universe 0–32767 and either control channel 1–512 or fixture base address 1–496.".into());
    }
    Ok(())
}
