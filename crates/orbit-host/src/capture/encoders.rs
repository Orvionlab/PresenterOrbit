use super::{encoder_command, ffmpeg_encoders, has_encoder, CaptureCodec};
use std::process::{Command, Stdio};

const HARDWARE_CODECS: &[CaptureCodec] = &[
    CaptureCodec::H264Nvenc,
    CaptureCodec::H265Nvenc,
    CaptureCodec::Av1Nvenc,
    CaptureCodec::H264Qsv,
    CaptureCodec::H265Qsv,
    CaptureCodec::Av1Qsv,
    CaptureCodec::H264Amf,
    CaptureCodec::H265Amf,
    CaptureCodec::Av1Amf,
    CaptureCodec::H264VideoToolbox,
    CaptureCodec::H265VideoToolbox,
];

impl CaptureCodec {
    pub(super) fn hardware_encoder(self) -> Option<&'static str> {
        Some(match self {
            Self::H264Nvenc => "h264_nvenc",
            Self::H265Nvenc => "hevc_nvenc",
            Self::Av1Nvenc => "av1_nvenc",
            Self::H264Qsv => "h264_qsv",
            Self::H265Qsv => "hevc_qsv",
            Self::Av1Qsv => "av1_qsv",
            Self::H264Amf => "h264_amf",
            Self::H265Amf => "hevc_amf",
            Self::Av1Amf => "av1_amf",
            Self::H264VideoToolbox => "h264_videotoolbox",
            Self::H265VideoToolbox => "hevc_videotoolbox",
            _ => return None,
        })
    }

    pub(super) fn hardware_options(self, command: &mut Command) {
        command.args(["-pix_fmt", "nv12"]);
        match self {
            Self::H264Nvenc | Self::H265Nvenc | Self::Av1Nvenc => {
                command.args(["-preset", "p4", "-tune", "ll"]);
            }
            Self::H264Amf | Self::H265Amf | Self::Av1Amf => {
                command.args(["-quality", "speed"]);
            }
            Self::H264VideoToolbox | Self::H265VideoToolbox => {
                command.args(["-allow_sw", "0", "-realtime", "1"]);
            }
            _ => {}
        }
        if matches!(
            self,
            Self::H265Nvenc | Self::H265Qsv | Self::H265Amf | Self::H265VideoToolbox
        ) {
            command.args(["-tag:v", "hvc1"]);
        }
    }
}

pub(crate) fn optional_codecs() -> Result<Vec<CaptureCodec>, String> {
    let encoders = ffmpeg_encoders()?;
    let mut available = Vec::new();
    if has_encoder(&encoders, "libsvtav1") || has_encoder(&encoders, "libaom-av1") {
        available.push(CaptureCodec::Av1);
    }
    for &codec in HARDWARE_CODECS {
        let Some(name) = codec
            .hardware_encoder()
            .filter(|name| has_encoder(&encoders, name))
        else {
            continue;
        };
        // A compiled encoder can still be unusable with the current GPU or driver.
        let mut command = encoder_command();
        command.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=s=320x192:r=30",
            "-frames:v",
            "1",
            "-c:v",
            name,
        ]);
        codec.hardware_options(&mut command);
        if command
            .args(["-b:v", "1000k", "-f", "null", "-"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
        {
            available.push(codec);
        }
    }
    Ok(available)
}
