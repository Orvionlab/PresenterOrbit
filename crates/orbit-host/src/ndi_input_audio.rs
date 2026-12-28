use super::*;
use crate::audio_input_config::MAX_AUDIO_SOURCE_CHANNELS;
use crate::ndi::NDIlibAudioFrameV3;

type FreeAudioFn = unsafe extern "C" fn(*mut c_void, *const NDIlibAudioFrameV3);

pub(crate) struct AudioReceiver {
    receiver: Receiver,
    free: FreeAudioFn,
}

pub(crate) struct RoutedAudio {
    pub rate: u32,
    pub samples: Vec<f32>,
    pub peaks: [f32; MAX_AUDIO_SOURCE_CHANNELS],
}

impl AudioReceiver {
    pub(crate) fn new(source: &NdiSource) -> Result<Self, String> {
        let receiver = Receiver::new(source, 10)?;
        let free = receiver._runtime.symbol(b"NDIlib_recv_free_audio_v3\0")?;
        Ok(Self { receiver, free })
    }

    pub(crate) fn poll_routed(
        &mut self,
        routing: &crate::audio_input_config::InputRoutingPlan,
    ) -> Result<Option<RoutedAudio>, String> {
        self.poll_with(|audio| unsafe { copy_audio(audio, routing) })
    }

    fn poll_with<T>(
        &mut self,
        copy: impl FnOnce(&NDIlibAudioFrameV3) -> Result<T, String>,
    ) -> Result<Option<T>, String> {
        let mut audio: NDIlibAudioFrameV3 = unsafe { std::mem::zeroed() };
        let kind = unsafe {
            (self.receiver.capture)(
                self.receiver.handle,
                std::ptr::null_mut(),
                &mut audio as *mut _ as *mut c_void,
                std::ptr::null_mut(),
                100,
            )
        };
        match kind {
            2 => {
                let result = copy(&audio);
                unsafe { (self.free)(self.receiver.handle, &audio) };
                result.map(Some)
            }
            FRAME_ERROR => Err("NDI audio receiver connection failed.".into()),
            _ => Ok(None),
        }
    }
}

unsafe fn copy_audio(
    frame: &NDIlibAudioFrameV3,
    routing: &crate::audio_input_config::InputRoutingPlan,
) -> Result<RoutedAudio, String> {
    validate_audio_frame(frame)?;
    if frame.no_channels < routing.source_channels as i32 {
        return Err("Selected NDI audio source channel is unavailable.".into());
    }
    let mut samples = Vec::with_capacity(frame.no_samples as usize * routing.bus_channels);
    let mut output = [0.0; crate::audio_input_config::MAX_AUDIO_INPUT_BUSES];
    let mut peaks = [0.0f32; MAX_AUDIO_SOURCE_CHANNELS];
    let sample = |channel, index| {
        let offset = channel * frame.channel_stride_in_bytes as usize + index * 4;
        frame.p_data.add(offset).cast::<f32>().read_unaligned()
    };
    for index in 0..frame.no_samples as usize {
        for (channel, peak) in peaks
            .iter_mut()
            .take(frame.no_channels as usize)
            .enumerate()
        {
            *peak = peak.max(sample(channel, index).abs());
        }
        routing.map_channel_frame(|channel| sample(channel, index), &mut output);
        samples.extend_from_slice(&output[..routing.bus_channels]);
    }
    Ok(RoutedAudio {
        rate: frame.sample_rate as u32,
        samples,
        peaks,
    })
}

unsafe fn validate_audio_frame(frame: &NDIlibAudioFrameV3) -> Result<(), String> {
    if !(8_000..=192_000).contains(&frame.sample_rate)
        || !(1..=64).contains(&frame.no_channels)
        || frame.no_samples <= 0
        || frame.no_samples > frame.sample_rate
        || frame.four_cc != u32::from_le_bytes(*b"FLTp")
        || frame.p_data.is_null()
        || frame.channel_stride_in_bytes < frame.no_samples * 4
        || frame.channel_stride_in_bytes > 4 * 192_000
    {
        return Err("NDI returned an invalid or unsupported audio frame.".into());
    }
    Ok(())
}
