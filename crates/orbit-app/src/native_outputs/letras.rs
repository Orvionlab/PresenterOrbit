//! Load one public Letras song in a private WebView on the helper's main thread.
use std::{
    cell::Cell,
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};

#[cfg(not(windows))]
use super::capture_process::platform;
#[cfg(windows)]
use super::web_capture as platform;

pub(super) fn run(url: &str) -> Result<(), String> {
    let url = orbit_host::lyrics::letras_url(url)?;
    let html = orbit_host::lyrics::with_letras_profile(|profile| {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
            CoInitializeEx(None, COINIT_APARTMENTTHREADED)
                .ok()
                .map_err(|e| e.to_string())?;
        }
        #[cfg(not(windows))]
        platform::initialize()?;
        let result = load(url.as_str(), profile);
        #[cfg(windows)]
        unsafe {
            windows::Win32::System::Com::CoUninitialize();
        }
        result
    })?;
    serde_json::to_writer(std::io::stdout().lock(), &html).map_err(|e| e.to_string())
}

fn load(url: &str, profile: &std::path::Path) -> Result<String, String> {
    let mut context = wry::WebContext::new(Some(profile.to_owned()));
    let ready = Rc::new(Cell::new(false));
    let loaded = ready.clone();
    let builder = wry::WebViewBuilder::new_with_web_context(&mut context)
        .with_incognito(true)
        .with_focused(false)
        .with_visible(false)
        .with_autoplay(false)
        .with_url(url)
        .with_navigation_handler(|url| orbit_host::lyrics::letras_url(&url).is_ok())
        .with_download_started_handler(|_, _| false)
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_on_page_load_handler(move |event, url| {
            loaded.set(
                matches!(event, wry::PageLoadEvent::Finished)
                    && orbit_host::lyrics::letras_url(&url).is_ok(),
            );
        });

    #[cfg(not(target_os = "linux"))]
    let parent = platform::browser_parent(800, 600)?;
    #[cfg(not(target_os = "linux"))]
    let web = builder.build_as_child(&parent).map_err(|e| e.to_string())?;
    #[cfg(target_os = "linux")]
    let (_parent, web) = {
        use gtk::prelude::*;
        use wry::WebViewBuilderExtUnix;
        let parent = gtk::Window::new(gtk::WindowType::Popup);
        let web = builder.build_gtk(&parent).map_err(|e| e.to_string())?;
        parent.realize();
        (parent, web)
    };
    let (send, recv) = mpsc::channel();
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        #[cfg(windows)]
        unsafe {
            super::win32::pump_messages();
        }
        #[cfg(not(windows))]
        platform::pump();
        if ready.replace(false) {
            let send = send.clone();
            web.evaluate_script_with_callback(
                "document.querySelector('.lyric-original')?.outerHTML ?? null",
                move |json| {
                    let _ = send.send(json);
                },
            )
            .map_err(|e| e.to_string())?;
        }
        if let Ok(json) = recv.try_recv() {
            return serde_json::from_str::<String>(&json)
                .map_err(|_| "No Letras lyrics on the page.".to_owned());
        }
        std::thread::sleep(Duration::from_millis(12));
    }
    Err("Letras page timed out.".into())
}
