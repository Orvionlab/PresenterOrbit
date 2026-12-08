use std::{
    ffi::{c_int, c_ulong},
    fs::File,
    io,
    os::fd::AsRawFd,
};

use super::{CameraMode, MAX_FORMATS};

const DISCRETE: u32 = 1;
const VIDEO_CAPTURE: u32 = 1;

unsafe extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
}

// V4L2 enumeration structs use only fixed-width fields, including across 32- and 64-bit kernels.
#[derive(Default)]
#[repr(C)]
struct PixelFormat {
    index: u32,
    kind: u32,
    flags: u32,
    description: [u8; 32],
    fourcc: u32,
    mbus_code: u32,
    reserved: [u32; 3],
}

#[derive(Default)]
#[repr(C)]
struct FrameSize {
    index: u32,
    fourcc: u32,
    kind: u32,
    sizes: [u32; 6],
    reserved: [u32; 2],
}

#[derive(Default)]
#[repr(C)]
struct FrameInterval {
    index: u32,
    fourcc: u32,
    width: u32,
    height: u32,
    kind: u32,
    intervals: [u32; 6],
    reserved: [u32; 2],
}

fn enumerate<T>(file: &File, number: u8, value: &mut T) -> io::Result<bool> {
    // All three VIDIOC_ENUM requests are _IOWR('V', number, struct ...).
    let request = (3 << 30)
        | ((size_of::<T>() as c_ulong) << 16)
        | (b'V' as c_ulong) << 8
        | c_ulong::from(number);
    loop {
        // The request specifies the size of the initialized C-layout enumeration struct.
        if unsafe { ioctl(file.as_raw_fd(), request, value as *mut T) } == 0 {
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        match error.kind() {
            io::ErrorKind::InvalidInput => return Ok(false),
            io::ErrorKind::Interrupted => continue,
            _ => return Err(error),
        }
    }
}

pub(super) fn list_formats(path: &str) -> Result<Vec<CameraMode>, String> {
    let query = || -> io::Result<_> {
        let file = File::open(path)?;
        let mut modes = Vec::new();
        for index in 0..64 {
            let mut format = PixelFormat {
                index,
                kind: VIDEO_CAPTURE,
                ..Default::default()
            };
            if !enumerate(&file, 2, &mut format)? {
                break;
            }
            for index in 0..256 {
                let mut size = FrameSize {
                    index,
                    fourcc: format.fourcc,
                    ..Default::default()
                };
                if !enumerate(&file, 74, &mut size)? {
                    break;
                }
                // V4L2 supplies endpoints for continuous and stepwise sizes.
                let sizes = if size.kind == DISCRETE {
                    [(size.sizes[0], size.sizes[1]); 2]
                } else {
                    [
                        (size.sizes[0], size.sizes[3]),
                        (size.sizes[1], size.sizes[4]),
                    ]
                };
                for (width, height) in
                    sizes
                        .into_iter()
                        .take(if size.kind == DISCRETE { 1 } else { 2 })
                {
                    frame_rates(&file, format.fourcc, width, height, &mut modes)?;
                    if modes.len() >= MAX_FORMATS {
                        return Ok(modes);
                    }
                }
            }
        }
        Ok(modes)
    };
    query().map_err(|error| format!("V4L2 could not enumerate formats for {path}: {error}"))
}

fn frame_rates(
    file: &File,
    fourcc: u32,
    width: u32,
    height: u32,
    modes: &mut Vec<CameraMode>,
) -> io::Result<()> {
    for index in 0..128 {
        let mut interval = FrameInterval {
            index,
            fourcc,
            width,
            height,
            ..Default::default()
        };
        if !enumerate(file, 75, &mut interval)? {
            break;
        }
        let count = if interval.kind == DISCRETE { 1 } else { 2 };
        for pair in interval.intervals.chunks_exact(2).take(count) {
            let fps = f64::from(pair[1]) / f64::from(pair[0]);
            let mode = CameraMode { width, height, fps };
            if mode.is_supported() && !modes.contains(&mode) {
                modes.push(mode);
            }
        }
        if interval.kind != DISCRETE {
            break;
        }
    }
    Ok(())
}
