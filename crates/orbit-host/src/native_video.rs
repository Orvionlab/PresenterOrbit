//! Narrow, synchronous ABI to the FFmpeg adapter built from video/decoder.c.
use super::{DecodedVideoFrame, VideoDecodeOptions, MAX_VIDEO_FRAME_BYTES};
use image::{DynamicImage, RgbImage};
use libloading::Library;
use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, OnceLock,
    },
};

type Receive =
    unsafe extern "C" fn(*mut c_void, *const u8, c_int, c_int, c_int, f64, f64, c_int) -> c_int;
type Decode = unsafe extern "C" fn(
    *const c_char,
    f64,
    c_int,
    c_int,
    c_int,
    c_int,
    *mut c_void,
    *const AtomicBool,
    unsafe extern "C" fn(*const AtomicBool) -> c_int,
    Receive,
    *mut c_char,
    usize,
) -> c_int;

struct DecoderLibrary {
    _library: Library,
    decode: Decode,
    prepare: unsafe extern "C" fn(),
}

fn load() -> Result<DecoderLibrary, String> {
    #[cfg(debug_assertions)]
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ffmpeg-dev/bin");
    #[cfg(not(debug_assertions))]
    let directory = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .ok_or("Missing application directory.")?
        .to_owned();
    let path = directory.join(format!("orbit-video.{}", std::env::consts::DLL_EXTENSION));
    // Only the pinned adapter is loaded. Its handle outlives all worker calls and callbacks.
    unsafe {
        #[cfg(windows)]
        let library = {
            use libloading::os::windows::{
                Library as Dll, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
            };
            Dll::load_with_flags(
                &path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
            .map(Library::from)
        };
        #[cfg(not(windows))]
        let library = Library::new(&path);
        let library = library.map_err(|e| format!("Cannot load {}: {e}", path.display()))?;
        let decode = *library
            .get::<Decode>(b"orbit_video_decode_v1\0")
            .map_err(|e| e.to_string())?;
        let prepare = *library
            .get::<unsafe extern "C" fn()>(b"orbit_video_prepare_v1\0")
            .map_err(|e| e.to_string())?;
        Ok(DecoderLibrary {
            _library: library,
            decode,
            prepare,
        })
    }
}

fn library() -> Result<&'static DecoderLibrary, String> {
    static LIBRARY: OnceLock<Result<DecoderLibrary, String>> = OnceLock::new();
    LIBRARY.get_or_init(load).as_ref().map_err(Clone::clone)
}

// A crashing GPU decoder takes its whole process down. Only the output process, which the UI restarts, takes that risk.
static HARDWARE_ALLOWED: AtomicBool = AtomicBool::new(false);

/// Lets this process try hardware video decoding first. The program output process calls this at startup.
pub fn allow_hardware_decoding() {
    HARDWARE_ALLOWED.store(true, Ordering::Relaxed);
    let _ = std::thread::Builder::new()
        .name("presenter-orbit-video-device".into())
        .spawn(|| {
            if let Ok(decoder) = library() {
                // The adapter only creates and keeps its shared accelerator device; failure leaves it to the first clip.
                unsafe { (decoder.prepare)() };
            }
        });
}

pub(super) fn available() -> Result<(), String> {
    library().map(|_| ())
}

struct Sink<'a> {
    duration: &'a AtomicU64,
    send: &'a mut dyn FnMut(DecodedVideoFrame) -> bool,
    emitted: bool,
    error: Option<String>,
}

unsafe extern "C" fn cancelled(token: *const AtomicBool) -> c_int {
    // The calling worker holds the token until avformat_close_input returns.
    unsafe { (*token).load(Ordering::Acquire).into() }
}

unsafe extern "C" fn receive(
    user: *mut c_void,
    data: *const u8,
    width: c_int,
    height: c_int,
    stride: c_int,
    position: f64,
    duration: f64,
    turns: c_int,
) -> c_int {
    // The adapter invokes this synchronously on the calling thread, once per borrowed RGB frame.
    let sink = unsafe { &mut *user.cast::<Sink<'_>>() };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if data.is_null()
            || !(1..=8192).contains(&width)
            || !(1..=8192).contains(&height)
            || stride < width * 3
            || stride > 8192 * 3 + 1024
            || !position.is_finite()
            || position < 0.
            || !duration.is_finite()
            || duration < 0.
            || !(0..=3).contains(&turns)
        {
            return Err("Invalid native video frame.");
        }
        let row = width as usize * 3;
        let size = row * height as usize;
        if size > MAX_VIDEO_FRAME_BYTES {
            return Err("Decoded video exceeds the frame budget.");
        }
        let mut pixels = Vec::with_capacity(size);
        for y in 0..height as usize {
            // av_frame_get_buffer provides height rows, each with at least width*3 readable bytes.
            pixels.extend_from_slice(unsafe {
                std::slice::from_raw_parts(data.add(y * stride as usize), row)
            });
        }
        let image = RgbImage::from_raw(width as u32, height as u32, pixels)
            .ok_or("Invalid video dimensions.")?;
        let image = match turns {
            1 => image::imageops::rotate90(&image),
            2 => image::imageops::rotate180(&image),
            3 => image::imageops::rotate270(&image),
            _ => image,
        };
        sink.duration.store(duration.to_bits(), Ordering::Release);
        sink.emitted = true;
        Ok((sink.send)(DecodedVideoFrame {
            image: Arc::new(DynamicImage::ImageRgb8(image)),
            position,
        }))
    }));
    match result.unwrap_or(Err("Native video frame delivery failed.")) {
        Ok(keep) => keep.into(),
        Err(error) => {
            sink.error = Some(error.into());
            0
        }
    }
}

pub(super) fn decode(
    path: &Path,
    start: f64,
    looping: bool,
    options: VideoDecodeOptions,
    cancellation: &AtomicBool,
    duration: &AtomicU64,
    mut send: impl FnMut(DecodedVideoFrame) -> bool,
) -> Result<(), String> {
    if !start.is_finite() || start < 0. {
        return Err("Invalid video start position.".into());
    }
    let path = CString::new(path.to_str().ok_or("Invalid UTF-8 video path.")?)
        .map_err(|e| e.to_string())?;
    let (w, h) = match options.max_size {
        Some((w @ 1..=8192, h @ 1..=8192)) => (w as i32, h as i32),
        Some(_) => return Err("Invalid video decode bounds.".into()),
        None => (0, 0),
    };
    let mut sink = Sink {
        duration,
        send: &mut send,
        emitted: false,
        error: None,
    };
    let decoder = library()?;
    for hardware in [true, false] {
        if hardware && (options.hardware_disabled || !HARDWARE_ALLOWED.load(Ordering::Relaxed)) {
            continue;
        }
        let mut error = [0 as c_char; 256];
        // The adapter neither retains pointers nor calls receive after it returns.
        let result = unsafe {
            (decoder.decode)(
                path.as_ptr(),
                start,
                looping.into(),
                hardware.into(),
                w,
                h,
                std::ptr::from_mut(&mut sink).cast(),
                cancellation,
                cancelled,
                receive,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if let Some(message) = sink.error.take() {
            return Err(message);
        }
        if cancellation.load(Ordering::Acquire) || (result >= 0 && sink.emitted) {
            return Ok(());
        }
        if hardware && !sink.emitted {
            continue;
        }
        if result >= 0 {
            return Err("FFmpeg did not produce a video frame.".into());
        }
        // av_strerror writes a nul-terminated diagnostic into the supplied buffer.
        let reason = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
        return Err(format!("FFmpeg video decode failed: {reason} ({result})"));
    }
    unreachable!("software decoding is always attempted after an unavailable accelerator")
}
