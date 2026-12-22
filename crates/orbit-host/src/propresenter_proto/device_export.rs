//! Audio inputs, recording presets and communication devices in the message layouts the
//! folder importer reads.
use serde_json::Value;

use super::{encode_playlist_url, put_message, put_string, put_uuid, put_varint};
use crate::capture::CaptureCodec;

const BAUD_RATES: [(u64, u64); 15] = [
    (1200, 0),
    (1800, 1),
    (2400, 2),
    (4800, 3),
    (7200, 4),
    (9600, 5),
    (14400, 7),
    (19200, 8),
    (28800, 9),
    (38400, 10),
    (57600, 11),
    (62500, 12),
    (76800, 13),
    (115200, 14),
    (230400, 15),
];

fn list<'a>(workspace: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    workspace[key].as_array().into_iter().flatten()
}

fn required<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value[key]
        .as_str()
        .filter(|text| !text.is_empty())
        .ok_or_else(|| format!("{key} is required for export."))
}

/// Everything these messages cannot hold, by setting.
pub(crate) fn losses(workspace: &Value) -> Vec<String> {
    let mut findings = Vec::new();
    for (key, encode) in [
        (
            "communicationDevices",
            encode_device as fn(&Value) -> Result<Vec<u8>, String>,
        ),
        ("audioInputs", encode_audio_input),
    ] {
        for (index, value) in list(workspace, key).enumerate() {
            if let Err(error) = encode(value) {
                findings.push(format!("workspace/{key}/{index}: {error}"));
            }
        }
    }
    for (index, preset) in list(workspace, "recordingPresets").enumerate() {
        let reference = format!("workspace/recordingPresets/{index}");
        match encode_preset(workspace, preset) {
            Err(error) => findings.push(format!("{reference}: {error}")),
            Ok(_) if capture(preset)["streamUrl"].is_string() => findings.push(format!(
                "{reference}: the stream key is a secret and must be entered again in ProPresenter"
            )),
            Ok(_) => {}
        }
    }
    for (index, device) in list(workspace, "communicationDevices").enumerate() {
        for key in ["input", "midi"] {
            if super::super::import_export_report::present(&device[key]) {
                findings.push(format!(
                    "workspace/communicationDevices/{index}/{key}: not included in the ProPresenter export"
                ));
            }
        }
    }
    findings
}

/// Writes the audio inputs and recording presets of `Configuration/Workspace`. What cannot be
/// written is left out and named by `losses`.
pub(super) fn encode_settings(workspace: &Value, bytes: &mut Vec<u8>) {
    let mut settings = Vec::new();
    let mut active = None;
    for preset in list(workspace, "recordingPresets") {
        let Ok(encoded) = encode_preset(workspace, preset) else {
            continue;
        };
        if preset["active"] == true {
            active = Some(encoded.clone());
        }
        put_message(2, encoded, &mut settings);
    }
    if let Some(active) = active {
        put_message(3, active, &mut settings);
    }
    if !settings.is_empty() {
        put_message(9, settings, bytes);
    }
    for input in list(workspace, "audioInputs") {
        if let Ok(encoded) = encode_audio_input(input) {
            put_message(11, encoded, bytes);
        }
    }
}

/// The `Configuration/Communications` document, when there is a device to write.
pub(crate) fn encode_communications(workspace: &Value) -> Option<Vec<u8>> {
    let mut document = Vec::new();
    for device in list(workspace, "communicationDevices") {
        if let Ok(encoded) = encode_device(device) {
            put_message(1, encoded, &mut document);
        }
    }
    (!document.is_empty()).then_some(document)
}

fn encode_audio_input(input: &Value) -> Result<Vec<u8>, String> {
    let mut value = Vec::new();
    put_uuid(1, required(input, "id")?, &mut value);
    put_string(2, required(input, "title")?, &mut value);
    let name = input["capture"]["deviceName"]
        .as_str()
        .or(input["deviceName"].as_str())
        .unwrap_or_default();
    if !name.is_empty() {
        let mut device = Vec::new();
        put_string(1, name, &mut device);
        put_message(3, device, &mut value);
    }
    let mode = match input["behaviorMode"].as_str() {
        Some("on") => 1,
        None | Some("off") => 2,
        Some("auto-on") => 3,
        Some("auto-off") => 4,
        Some(mode) => return Err(format!("behavior {mode:?} has no ProPresenter equivalent")),
    };
    let mut behavior = Vec::new();
    put_message(mode, Vec::new(), &mut behavior);
    put_message(5, behavior, &mut value);
    Ok(value)
}

fn encode_device(device: &Value) -> Result<Vec<u8>, String> {
    let mut value = Vec::new();
    put_uuid(1, required(device, "id")?, &mut value);
    put_string(2, required(device, "title")?, &mut value);
    if let Some(name) = device["deviceType"].as_str() {
        let kind = (0..=23)
            .find(|kind| super::communication_device_type(*kind) == Some(name))
            .ok_or_else(|| format!("device type {name:?} has no ProPresenter equivalent"))?;
        put_varint(3, kind, &mut value);
    }
    if device["connected"] == true {
        put_varint(5, 1, &mut value);
    }
    let mut hardware = Vec::new();
    let field = match device["transport"].as_str() {
        Some(transport @ ("tcp" | "udp")) => {
            if let Some(address) = device["address"].as_str() {
                put_string(3, address, &mut hardware);
            }
            if let Some(port) = device["port"].as_u64() {
                put_varint(4, port, &mut hardware);
            }
            if transport == "tcp" {
                8
            } else {
                9
            }
        }
        Some("midi") => 11,
        Some("serial") => {
            let serial = &device["serial"];
            let unsupported = |key: &str| {
                format!(
                    "serial {key} {} has no ProPresenter equivalent",
                    serial[key]
                )
            };
            put_string(1, required(serial, "path")?, &mut hardware);
            let speed = BAUD_RATES
                .iter()
                .find(|(rate, _)| serial["baudRate"] == *rate)
                .ok_or_else(|| unsupported("baudRate"))?
                .1;
            put_varint(3, speed, &mut hardware);
            let bits = serial["dataBits"]
                .as_u64()
                .filter(|bits| (5..=8).contains(bits))
                .ok_or_else(|| unsupported("dataBits"))?;
            put_varint(4, bits - 5, &mut hardware);
            let parity = ["none", "odd", "even"]
                .iter()
                .position(|parity| serial["parity"] == *parity)
                .ok_or_else(|| unsupported("parity"))?;
            put_varint(5, parity as u64, &mut hardware);
            let stop = serial["stopBits"]
                .as_u64()
                .filter(|bits| (1..=2).contains(bits))
                .ok_or_else(|| unsupported("stopBits"))?;
            put_varint(6, stop - 1, &mut hardware);
            let flow = ["none", "hardware"]
                .iter()
                .position(|flow| serial["flowControl"] == *flow)
                .ok_or_else(|| unsupported("flowControl"))?;
            put_varint(7, flow as u64, &mut hardware);
            put_varint(8, flow as u64, &mut hardware);
            7
        }
        None => return Ok(value),
        Some(transport) => {
            return Err(format!(
                "connection {transport:?} has no ProPresenter equivalent"
            ))
        }
    };
    put_message(field, hardware, &mut value);
    Ok(value)
}

/// The finished settings of a recording preset, or the draft an import left to complete.
fn capture(preset: &Value) -> &Value {
    if preset["capture"].is_object() {
        &preset["capture"]
    } else {
        &preset["captureDraft"]
    }
}

fn encode_preset(workspace: &Value, preset: &Value) -> Result<Vec<u8>, String> {
    let id = required(preset, "id")?;
    let mut value = Vec::new();
    put_uuid(1, id, &mut value);
    put_string(2, required(preset, "title")?, &mut value);
    let capture = capture(preset);
    if !capture.is_object() {
        return Ok(value);
    }
    let mut stream = Vec::new();
    put_uuid(1, &format!("{id}/stream"), &mut stream);
    if let Some(screen) = capture["sourceScreenId"]
        .as_str()
        .filter(|id| !id.is_empty())
    {
        let mut source = Vec::new();
        put_uuid(1, screen, &mut source);
        let name = workspace["screenConfig"][screen]["label"]
            .as_str()
            .unwrap_or(screen);
        put_string(2, name, &mut source);
        put_message(2, source, &mut stream);
    }

    let mut encoder = Vec::new();
    if capture["codec"] != "" {
        let codec: CaptureCodec = serde_json::from_value(capture["codec"].clone())
            .map_err(|error| format!("recording codec is invalid: {error}"))?;
        put_varint(1, codec_number(codec)?, &mut encoder);
    }
    for (field, key, scale) in [
        (2, "width", 1),
        (3, "height", 1),
        // The protobuf stores bitrates in bit/s.
        (6, "bitrateKbps", 1000),
        (7, "audioBitrateKbps", 1000),
    ] {
        if let Some(number) = capture[key].as_u64() {
            put_varint(field, number * scale, &mut encoder);
        }
    }
    let rate = match (capture["fps"].as_u64(), capture["ntsc"] == true) {
        (None | Some(0), _) => 0,
        (Some(24), false) => 1,
        (Some(25), false) => 2,
        (Some(30), true) => 3,
        (Some(30), false) => 4,
        (Some(50), false) => 5,
        (Some(60), true) => 6,
        (Some(60), false) => 7,
        (Some(fps), _) => return Err(format!("{fps} frames per second is not in ProPresenter")),
    };
    put_varint(5, rate, &mut encoder);
    put_message(3, encoder, &mut stream);

    let streams = capture["streamUrl"].as_str();
    if let Some(address) = streams {
        let mut rtmp = Vec::new();
        put_string(1, address, &mut rtmp);
        let mut destination = Vec::new();
        put_message(2, rtmp, &mut destination);
        put_message(4, destination, &mut stream);
    }
    if streams.is_none() || capture["saveLocalCopy"] == true {
        let mut disk = Vec::new();
        if let Some(folder) = capture["outputDirectory"]
            .as_str()
            .filter(|folder| !folder.is_empty())
        {
            let url = crate::workspace_export::file_url(std::path::Path::new(folder))?;
            put_message(1, encode_playlist_url(&url, &Default::default()), &mut disk);
        }
        match capture["container"].as_str() {
            Some("mov") => put_varint(2, 1, &mut disk),
            Some("mp4") => put_varint(2, 2, &mut disk),
            _ => {}
        }
        let mut destination = Vec::new();
        put_message(1, disk, &mut destination);
        put_message(4, destination, &mut stream);
    }
    if let Some(channels) = capture["audioMap"].as_array() {
        for (channel, sources) in channels.iter().enumerate() {
            let mut map = Vec::new();
            put_varint(1, channel as u64, &mut map);
            for source in sources.as_array().into_iter().flatten() {
                let source = source
                    .as_u64()
                    .filter(|source| *source > 0)
                    .ok_or("the recording audio routing is invalid")?;
                put_varint(2, source - 1, &mut map);
            }
            put_message(5, map, &mut stream);
        }
        put_varint(6, 1, &mut stream);
    }
    put_message(3, stream, &mut value);
    Ok(value)
}

/// Which chip encodes H.264 or H.265 is a choice of this computer, not of the preset.
fn codec_number(codec: CaptureCodec) -> Result<u64, String> {
    use CaptureCodec::*;
    Ok(match codec {
        H264 | H264Nvenc | H264Qsv | H264Amf | H264VideoToolbox => 1,
        H265 | H265Nvenc | H265Qsv | H265Amf | H265VideoToolbox => 2,
        ProResProxy => 3,
        ProResLt => 4,
        ProRes => 5,
        ProResHq => 6,
        Hap => 9,
        HapAlpha => 10,
        HapQ => 11,
        Av1 | Av1Nvenc | Av1Qsv | Av1Amf => return Err("ProPresenter cannot record in AV1".into()),
    })
}
