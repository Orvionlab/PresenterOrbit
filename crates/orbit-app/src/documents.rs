//! OS document activation enters the same confirmation screens as a manual import.
use crate::AppView;
use futures::{
    channel::mpsc::{unbounded, UnboundedReceiver},
    StreamExt,
};
use gpui::{App, Application, WeakEntity};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub fn supported(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("orbitpackage" | "orbitworkspace" | "orbitbundle")
    )
}

pub fn listen(
    application: &Application,
    host: &orbit_host::Host,
    document: Option<PathBuf>,
) -> Result<Option<UnboundedReceiver<Option<PathBuf>>>, String> {
    let (sender, receiver) = unbounded();
    {
        let events = sender.clone();
        if host.forward_document(document.as_deref(), move |path| {
            events.unbounded_send(path).is_ok()
        })? {
            return Ok(None);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let events = sender.clone();
        application.on_reopen(move |_| {
            let _ = events.unbounded_send(None);
        });
    }
    if let Some(path) = document {
        sender
            .unbounded_send(Some(path))
            .map_err(|e| e.to_string())?;
    }
    application.on_open_urls(move |urls| {
        for url in urls {
            if let Some(path) = url::Url::parse(&url)
                .ok()
                .and_then(|url| url.to_file_path().ok())
                .filter(|path| supported(path))
            {
                let _ = sender.unbounded_send(Some(path));
            }
        }
    });
    Ok(Some(receiver))
}

pub fn dispatch(
    mut documents: UnboundedReceiver<Option<PathBuf>>,
    view: WeakEntity<AppView>,
    window: gpui::AnyWindowHandle,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        while let Some(request) = documents.next().await {
            if let Some(path) = request {
                if !path.is_absolute() || !supported(&path) {
                    continue;
                }
                while let Ok(false) = view.update(cx, |v, cx| v.open_document(&path, cx)) {
                    cx.background_executor()
                        .timer(Duration::from_millis(150))
                        .await;
                }
                if path.extension().is_none_or(|ext| ext != "orbitbundle") {
                    continue;
                }
            }
            let _ = window.update(cx, |_, window, cx| {
                #[cfg(any(windows, target_os = "macos"))]
                if let Some(view) = view.upgrade() {
                    view.read(cx).restore(window);
                }
                #[cfg(not(any(windows, target_os = "macos")))]
                {
                    let _ = cx;
                    window.activate_window();
                }
            });
        }
    })
    .detach();
}
