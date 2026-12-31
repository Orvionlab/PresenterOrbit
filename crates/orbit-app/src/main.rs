// The default text style in canvas/editing.rs is one json! literal, which exceeds the default limit.
#![recursion_limit = "256"]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod appearance;
mod automation;
mod auxiliary;
mod bibles;
mod canvas;
mod carry_over;
mod charts;
mod collections;
mod cues;
mod desktop;
#[cfg(all(debug_assertions, feature = "dev-hot-reload"))]
mod dev_hot_reload;
mod documents;
mod error_reports;
mod external;
mod foreground;
mod gap;
mod imports;
mod inline_name;
mod keys;
mod layout;
mod locked;
mod main_window;
mod mcp;
mod media;
mod native_outputs;
mod native_window;
mod output;
mod output_process;
mod panic_hook;
mod resolution;
mod services;
mod settings;
mod shell;

mod showcase;
mod startup;
mod state;

mod theme_picker;
mod tickers;
mod tokens;
mod transfers;
mod transitions;
mod updates;
mod view;
mod windows;
mod workspaces;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use futures::{channel::mpsc::unbounded, StreamExt};
use gpui::{
    point, px, size, App, AppContext, Bounds, Context, Entity, Render, Task, TitlebarOptions,
    Window, WindowBounds, WindowOptions,
};
use orbit_host::Host;
use orbit_ui::controls::Root;
use orbit_ui::{init_theme, AppearanceSettings, Assets, Translator};

use auxiliary::AuxiliaryWindows;
use foreground::MainWindow;
use native_window::PlatformControl;
use shell::ForegroundMessage;
use showcase::ShowcaseView;
use tokens::TokenView;
use view::{AppView, ShellServices};

/// The Tauri app's initial and minimum main window size, in logical pixels.
const MAIN_SIZE: (f32, f32) = (1440., 920.);
const MAIN_MINIMUM_SIZE: (f32, f32) = (1120., 720.);

#[derive(Debug, Default, PartialEq)]
struct Arguments {
    document: Option<PathBuf>,
    workspace: Option<PathBuf>,
    tokens: bool,
    showcase: bool,
    data_dir: Option<PathBuf>,
}

/// `--workspace <path>` opens that workspace instead of the one in settings. `--data-dir <path>` keeps settings and
/// app data in that folder instead of the user's data folder (and skips the settings import). `--tokens` also
/// opens the token screen.
fn parse_arguments(mut arguments: impl Iterator<Item = String>) -> Result<Arguments, String> {
    let mut parsed = Arguments::default();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--workspace" => {
                parsed.workspace = Some(PathBuf::from(
                    arguments
                        .next()
                        .ok_or_else(|| "--workspace requires a path.".to_string())?,
                ))
            }
            "--data-dir" => {
                parsed.data_dir = Some(PathBuf::from(
                    arguments
                        .next()
                        .ok_or_else(|| "--data-dir requires a path.".to_string())?,
                ))
            }
            "--tokens" => parsed.tokens = true,
            "--showcase" => parsed.showcase = true,
            file if parsed.document.is_none()
                && documents::supported(std::path::Path::new(file)) =>
            {
                parsed.document =
                    Some(std::path::absolute(file).map_err(|error| error.to_string())?);
            }
            other => return Err(format!("Unknown argument '{other}'.")),
        }
    }
    Ok(parsed)
}

fn startup_arguments() -> Result<Arguments, String> {
    let arguments = std::env::args().skip(1);
    // dx 0.7 splits --args on whitespace, including quoted Windows paths.
    #[cfg(all(debug_assertions, feature = "dev-hot-reload"))]
    let arguments = {
        let extra = match std::env::var("PRESENTER_ORBIT_HOT_ARGS") {
            Ok(json) => dev_hot_reload::arguments(&json)?,
            Err(std::env::VarError::NotPresent) => Vec::new(),
            Err(error) => return Err(format!("Invalid PRESENTER_ORBIT_HOT_ARGS: {error}")),
        };
        arguments.chain(extra)
    };
    parse_arguments(arguments)
}

fn open_window<V: Render + 'static>(
    cx: &mut App,
    title: &'static str,
    offset: f32,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static,
) {
    let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: bounds.origin + point(px(offset), px(offset)),
            ..bounds
        })),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let opening = cx.open_window(options, |window, cx| cx.new(|cx| build(window, cx)));
    cx.spawn(async move |_| opening.await.expect("a window opens"))
        .detach();
}

/// A window under `gpui-base`'s root, which binds Tab traversal.
fn open_rooted_window<V: Render + 'static>(
    cx: &mut App,
    title: &'static str,
    offset: f32,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static,
) {
    open_window(cx, title, offset, |window, cx: &mut Context<Root>| {
        let view = cx.new(|cx| build(window, cx));
        Root::new(view, window, cx)
    });
}

/// The main window is created hidden: the saved preferences decide whether it shows, minimizes, or goes to the
/// tray, and the first frame must not appear before that is known.
pub fn open_main_window(
    cx: &mut App,
    host: Host,
    workspace: Option<PathBuf>,
    services: ShellServices,
) -> Task<Result<MainWindow, String>> {
    open_main_window_sized(cx, host, workspace, services, MAIN_SIZE)
}

pub fn open_main_window_sized(
    cx: &mut App,
    host: Host,
    workspace: Option<PathBuf>,
    services: ShellServices,
    (width, height): (f32, f32),
) -> Task<Result<MainWindow, String>> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(width), px(height)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some("Presenter Orbit".into()),
            appears_transparent: cfg!(any(target_os = "windows", target_os = "macos")),
            // AppKit positions the native 14-point buttons by their top-left corner.
            traffic_light_position: cfg!(target_os = "macos")
                .then(|| point(px(10.), px((layout::MENU_BAR_HEIGHT - 14.) / 2.))),
        }),
        app_owns_titlebar_drag: cfg!(target_os = "macos"),
        window_decorations: Some(gpui::WindowDecorations::Client),
        show: false,
        focus: false,
        window_min_size: Some(size(px(MAIN_MINIMUM_SIZE.0), px(MAIN_MINIMUM_SIZE.1))),
        ..Default::default()
    };
    let built: Rc<RefCell<Option<Entity<AppView>>>> = Rc::default();
    let capture = built.clone();
    let opening = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| AppView::new(host, workspace, services, window, cx));
        *capture.borrow_mut() = Some(view.clone());
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |_| {
        let window = opening.await.map_err(|error| error.to_string())?;
        let view = built
            .borrow_mut()
            .take()
            .ok_or_else(|| "The main window did not build its view.".to_string())?;
        Ok(MainWindow {
            window: window.into(),
            view,
        })
    })
}

/// The bundled sample themes and stage layouts: `resources/Sample Content` next to the executable, the layout the
/// Tauri bundle installs. Only a development build may use the source tree instead.
fn sample_content_root(executable: &std::path::Path) -> Result<PathBuf, String> {
    // Next to the executable; inside a macOS bundle, in `Contents/Resources`.
    let installed = executable
        .parent()
        .into_iter()
        .flat_map(|folder| {
            [
                folder.join("resources").join("Sample Content"),
                folder.join("../Resources/resources/Sample Content"),
            ]
        })
        .find(|folder| folder.is_dir());
    if let Some(folder) = installed {
        return Ok(folder);
    }
    if cfg!(debug_assertions) {
        return Ok(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources/Sample Content"));
    }
    Err("The bundled Sample Content folder is missing next to the executable.".into())
}

fn main() {
    #[cfg(all(not(test), any(windows, target_os = "macos", target_os = "linux")))]
    if std::env::args().nth(1).as_deref() == Some("--letras-song") {
        let mut args = std::env::args().skip(2);
        let result = match (args.next(), args.next()) {
            (Some(url), None) => native_outputs::read_letras(&url),
            _ => Err("Expected one Letras song URL.".into()),
        };
        if let Err(error) = result {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--mcp") {
        if let Err(error) = parse_arguments(std::env::args().skip(2))
            .and_then(|args| args.data_dir.map_or_else(carry_over::data_directory, Ok))
            .and_then(mcp::run)
        {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--crash-monitor") {
        if let Err(error) = error_reports::crashes::monitor(std::env::args().skip(2)) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    orbit_host::initialize_sample_content(
        std::env::current_exe()
            .map_err(|error| error.to_string())
            .and_then(|executable| sample_content_root(&executable))
            .expect("Sample content location failed"),
    )
    .expect("Sample content initialization failed");
    #[cfg(all(not(test), any(target_os = "macos", target_os = "linux")))]
    if native_outputs::run_capture_helper() {
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--output-process") {
        let code = output_process::run_process(std::env::args().skip(2));
        error_reports::flush();
        std::process::exit(code);
    }
    #[cfg(all(feature = "web-fill-acceptance", not(test)))]
    if std::env::args().nth(1).as_deref() == Some("--web-fill-acceptance") {
        native_outputs::acceptance::run();
        return;
    }
    let arguments = match startup_arguments() {
        Ok(arguments) => arguments,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    let (sender, mut receiver) = unbounded::<ForegroundMessage>();
    let import = if arguments.data_dir.is_none() {
        match carry_over::import_for_first_start() {
            Ok(imported) => imported,
            Err(error) => {
                eprintln!("{error}");
                #[cfg(windows)]
                {
                    use ::windows::{
                        core::{w, HSTRING},
                        Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK},
                    };
                    unsafe {
                        MessageBoxW(
                            None,
                            &HSTRING::from(error),
                            w!("Presenter Orbit"),
                            MB_OK | MB_ICONERROR,
                        );
                    }
                }
                std::process::exit(1);
            }
        }
    } else {
        false
    };
    let attempt = match arguments
        .data_dir
        .clone()
        .map_or_else(carry_over::data_directory, Ok)
    {
        Ok(directory) => match updates::recovery::begin_start(&directory) {
            updates::recovery::Start::Continue(attempt) => attempt.map(Rc::new),
            updates::recovery::Start::Updating => return,
        },
        // The host reports the missing folder in the window.
        Err(_) => None,
    };
    let (host, host_services) =
        shell::build_controller_host(sender.clone(), arguments.data_dir.clone());
    match host.path().app_data_dir() {
        Ok(directory) => {
            error_reports::install(directory.clone(), "app");
            if attempt
                .as_ref()
                .is_some_and(|attempt| attempt.previous_failed)
            {
                updates::recovery::ask_for_crash_files(&directory);
            }
        }
        Err(error) => eprintln!("[error-reports] {error}"),
    }
    if import {
        orbit_host::record_diagnostic(
            &host,
            "settings-imported",
            orbit_host::diagnostics::LogLevel::Info,
            "startup",
            Some("Transferred application data from the previous profile directory."),
        );
    }
    panic_hook::install(host.clone());
    let shutdown_host = host.clone();
    let shutdown_outputs = host_services.outputs.clone();

    let application = gpui_platform::application().with_assets(Assets);
    let Some(documents) = documents::listen(&application, &host, arguments.document)
        .unwrap_or_else(|error| {
            eprintln!("Cannot open document: {error}");
            orbit_host::record_diagnostic(
                &host,
                "document-listener-failed",
                orbit_host::diagnostics::LogLevel::Error,
                "startup",
                Some(&error),
            );
            std::process::exit(1)
        })
    else {
        if let Some(attempt) = &attempt {
            attempt.succeeded();
        }
        return;
    };
    application.run(move |cx: &mut App| {
        #[cfg(windows)]
        error_reports::crashes::watch_for_hangs(cx);
        foreground::stop_output_on_quit(cx, host.clone());
        if let Some(attempt) = &attempt {
            let quitting = attempt.clone();
            cx.on_app_quit(move |_| {
                quitting.succeeded();
                std::future::ready(())
            })
            .detach();
        }
        cx.set_global(Translator::new("en"));
        init_theme(cx, AppearanceSettings::default(), cx.window_appearance());
        let control: Rc<dyn native_window::WindowControl> = Rc::new(PlatformControl::new(cx));
        AuxiliaryWindows::install(
            cx,
            host.clone(),
            host_services.registry.clone(),
            control.clone(),
        );
        let services = ShellServices {
            control,
            minimize_to_tray: host_services.minimize_to_tray.clone(),
        };
        let startup_host = host.clone();
        let update_host = host.clone();
        let link_sender = sender.clone();
        let opening = open_main_window(cx, host, arguments.workspace, services);
        // The graphics driver takes seconds over this shader after an update, so start before the editor opens.
        orbit_host::motion_background::warm_up();
        cx.spawn(async move |cx| {
            let main = opening.await.expect("the main window opens");
            cx.update(|cx| {
                if let Some(attempt) = attempt {
                    cx.spawn(async move |cx| {
                        cx.background_executor()
                            .timer(updates::recovery::STARTED_AFTER)
                            .await;
                        attempt.succeeded();
                    })
                    .detach();
                }
                let view = main.view.downgrade();
                cx.spawn(async move |cx| {
                    let answer = cx
                        .background_spawn(async move {
                            let general = orbit_host::start_host(&startup_host)?;
                            orbit_host::start_tickers(&startup_host)
                                .map_err(|error| error.to_string())?;
                            let depth = general["renderingBitDepth"]
                                .as_str()
                                .ok_or("The general settings have no rendering bit depth.")?;
                            shell::start_output_link(
                                &startup_host,
                                link_sender,
                                depth.to_string(),
                            )?;
                            Ok::<_, String>(updates::startup_check_enabled(&general))
                        })
                        .await;
                    let host = update_host;
                    let check = answer.unwrap_or_else(|error| {
                        let _ = view.update(cx, |view, cx| view.fail_host_startup(error, cx));
                        host.path()
                            .app_data_dir()
                            .is_ok_and(|directory| updates::recovery::check_enabled(&directory))
                    });
                    if check {
                        let status = cx
                            .background_spawn(async move { host.updater().check(&host, true) })
                            .await;
                        match status {
                            Ok(status) => {
                                let _ = view.update(cx, |view, cx| view.offer_update(status, cx));
                            }
                            Err(error) => eprintln!("[app-updates] {error}"),
                        }
                    }
                })
                .detach();
                if let Err(error) = AuxiliaryWindows::prepare(cx) {
                    eprintln!("[auxiliary-windows] {error}");
                }
                documents::dispatch(documents, main.view.downgrade(), main.window, cx);
                if arguments.tokens {
                    open_window(cx, "Presenter Orbit tokens", 40.0, TokenView::new);
                }
                if arguments.showcase {
                    open_rooted_window(cx, "Presenter Orbit showcase", 80.0, ShowcaseView::new);
                }
                let main_id = main.window.window_id();
                cx.on_window_closed(move |cx, closed| {
                    foreground::handle_window_closed(cx, main_id, closed)
                })
                .detach();
                cx.activate(true);
                cx.spawn(async move |cx| {
                    while let Some(message) = receiver.next().await {
                        cx.update(|cx| foreground::handle_message(cx, &main, message));
                    }
                })
                .detach();
            });
        })
        .detach();
    });
    foreground::stop_output(&shutdown_host);
    orbit_host::stop_host(&shutdown_host);
    shutdown_outputs.shutdown();
    orbit_host::motion_background::finish_warm_up();
    error_reports::flush();
}
