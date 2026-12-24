//! macOS delivers silence instead of an error while microphone access is missing, so it is checked before opening.

#[cfg(target_os = "macos")]
pub(crate) fn require_access() -> Result<(), String> {
    use objc2::{class, msg_send, runtime::Bool};
    use objc2_foundation::ns_string;

    #[link(name = "AVFoundation", kind = "framework")]
    extern "C" {}
    static REQUEST: std::sync::Once = std::sync::Once::new();

    // The value of `AVMediaTypeAudio`.
    let audio = ns_string!("soun");
    let device = class!(AVCaptureDevice);
    // SAFETY: the selectors and their argument and result types match AVCaptureDevice; both are thread-safe.
    let status: isize = unsafe { msg_send![device, authorizationStatusForMediaType: audio] };
    match status {
        3 => Ok(()),
        0 => {
            REQUEST.call_once(|| {
                let answered = block2::RcBlock::new(|_granted: Bool| {});
                let () = unsafe {
                    msg_send![device, requestAccessForMediaType: audio, completionHandler: &*answered]
                };
            });
            Err("Allow microphone access for Presenter Orbit, then try again.".into())
        }
        _ => Err("Microphone access is off. Allow Presenter Orbit in System Settings > Privacy & Security > Microphone.".into()),
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn require_access() -> Result<(), String> {
    Ok(())
}
