use super::{click, context, seed, support, Scenario};
use gpui::{AppContext, TestAppContext, VisualTestContext};
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, Instant},
};

fn call(app: &Scenario, method: &str, args: Vec<Value>) -> Value {
    crate::state::runtime::output_call(&app.host, method, args).unwrap()
}

fn frames(app: &Scenario) -> u64 {
    call(app, "getCaptureStatus", vec![])["framesWritten"]
        .as_u64()
        .unwrap()
}

fn recorded_pixel(path: &Path, seconds: f64) -> [u8; 4] {
    let scene = json!({"presentationThemeSlide":{"width":64,"height":36,"layers":[{
        "type":"Video","mediaType":"video","sourcePath":path,
        "bounds":{"x":0,"y":0,"width":64,"height":36},
        "mediaPlaybackState":{"status":"paused","currentTime":seconds,"clockRevision":seconds.to_bits()}
    }]}});
    let mut compositor = orbit_host::native_compositor::NativeCompositor::new_static_preview();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let frame = compositor
            .try_render_preview_for("freeze-recording", &scene, 64, 36)
            .unwrap();
        if !frame.dynamic_media {
            let offset = (18 * 64 + 32) * 4;
            return frame.pixels[offset..offset + 4].try_into().unwrap();
        }
        assert!(
            Instant::now() < deadline,
            "The recorded frame did not decode"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn recorded_codecs(path: &Path) -> Vec<String> {
    let probe = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_name",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(
        probe.status.success(),
        "{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    String::from_utf8(probe.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn capture_settings_window(
    runtime: crate::state::runtime::Runtime,
    cx: &mut TestAppContext,
) -> VisualTestContext {
    let window = cx.add_window(move |window, cx| {
        let view = cx.new(|cx| {
            let mut view = crate::settings::SettingsView::new(runtime, cx);
            view.select("capture", cx);
            view
        });
        orbit_ui::controls::Root::new(view, window, cx)
    });
    let visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    visual
}

#[gpui::test]
fn capture_settings_edit_encoding_and_manage_presets_from_the_menus(cx: &mut TestAppContext) {
    let files = support::Folder::new();
    let mut app =
        Scenario::new(cx, false, |host| {
            let path =
                host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
            let snapshot = host
                .invoke("readWorkspaceSnapshot", vec![path.clone()])
                .unwrap();
            let screen = snapshot["workspace"]["screenConfig"]
                .as_object()
                .unwrap()
                .iter()
                .find(|(_, screen)| screen["type"] == "audience")
                .unwrap()
                .0;
            host.invoke("saveCapturePreset", vec![path, json!({
            "id": "capture-original", "title": "Original capture", "sourceScreenId": screen,
            "width": 1280, "height": 720, "fps": 30, "bitrateKbps": 10000,
            "outputDirectory": files.0
        }), snapshot["revision"].clone()]).unwrap();
        });
    let runtime = app.runtime(cx);
    let mut visual = capture_settings_window(runtime.clone(), cx);
    assert!(app
        .host
        .invoke("listOptionalCaptureCodecs", vec![json!(true)])
        .is_err());
    let choose = |visual: &mut VisualTestContext, trigger: &str, index| {
        click(visual, trigger);
        click(visual, &format!("select-option-{index}"));
    };
    assert!(visual
        .debug_bounds("select-capture-audio-bitrate-trigger")
        .is_none());
    assert!(visual.debug_bounds("capture-status").is_none());
    click(&mut visual, "button-capture-routing");
    assert!(visual.debug_bounds("capture-routing-matrix").is_some());
    click(&mut visual, "capture-map-0-2");
    click(&mut visual, "button-capture-routing");
    choose(&mut visual, "select-capture-encoding-trigger", 8);
    choose(&mut visual, "select-capture-audio-bitrate-trigger", 7);
    click(&mut visual, "button-capture-dialog-cancel");
    choose(&mut visual, "select-capture-encoding-trigger", 8);
    choose(&mut visual, "select-capture-frame-rate-trigger", 5);
    choose(&mut visual, "select-capture-video-bitrate-trigger", 1);
    choose(&mut visual, "select-capture-audio-bitrate-trigger", 0);
    click(&mut visual, "button-capture-encoding-apply");
    click(&mut visual, "button-capture-preset");
    click(&mut visual, "menu-item-Save as…");
    visual.simulate_input("Compact stream");
    click(&mut visual, "button-capture-name-apply");
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime.content.read(cx).workspace["recordingPresets"]
                .as_array()
                .unwrap()
                .len()
                == 2
        })
    });
    let saved = app.snapshot();
    let copy = &saved["recordingPresets"][1]["capture"];
    assert_eq!(copy["title"], "Compact stream");
    assert_eq!(copy["fps"], 60);
    assert_eq!(copy["ntsc"], true);
    assert_eq!(copy["bitrateKbps"], 1500);
    assert_eq!(copy["audioBitrateKbps"], 24);
    assert_eq!(copy["audioMap"], json!([[1, 2], [2]]));
    assert_eq!(saved["recordingPresets"][0]["capture"]["fps"], 30);

    click(&mut visual, "button-capture-preset");
    click(&mut visual, "menu-item-Rename…");
    support::primary_shortcut(&mut visual, "a");
    visual.simulate_input("Renamed capture");
    click(&mut visual, "button-capture-name-apply");
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime.content.read(cx).workspace["recordingPresets"][1]["title"] == "Renamed capture"
        })
    });
    let path =
        app.host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
    let saved = app
        .host
        .invoke("readWorkspaceSnapshot", vec![path.clone()])
        .unwrap();
    assert!(app
        .host
        .invoke(
            "renameCapturePreset",
            vec![
                path,
                json!({"id": copy["id"], "title": " "}),
                saved["revision"].clone()
            ]
        )
        .is_err());
    assert_eq!(
        app.snapshot()["recordingPresets"][1]["capture"]["title"],
        "Renamed capture"
    );

    choose(&mut visual, "select-capture-encoding-trigger", 3);
    click(&mut visual, "button-capture-preset");
    click(&mut visual, "menu-item-Save");
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime.content.read(cx).workspace["recordingPresets"][1]["capture"]["audioBitrateKbps"]
                == 128
        })
    });
    click(&mut visual, "button-capture-preset");
    click(&mut visual, "menu-item-Delete");
    click(&mut visual, "button-capture-delete-confirm");
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime.content.read(cx).workspace["recordingPresets"]
                .as_array()
                .unwrap()
                .len()
                == 1
        })
    });
    click(&mut visual, "button-capture-preset");
    assert!(visual.debug_bounds("menu-item-No preset").is_some());
}

#[gpui::test]
fn capture_stream_saves_a_local_copy_and_keeps_the_key_out_of_workspace(cx: &mut TestAppContext) {
    let files = support::Folder::new();
    let local = files.0.join("Operator's recordings");
    std::fs::create_dir(&local).unwrap();
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("rtmp://127.0.0.1:{port}/live");
    let key = "orbit-e2e-stream-key";
    let mut app = Scenario::new(cx, true, |host| {
        seed(host);
        let path =
            host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
        let snapshot = host
            .invoke("readWorkspaceSnapshot", vec![path.clone()])
            .unwrap();
        let screen = snapshot["workspace"]["screenConfig"]
            .as_object()
            .unwrap()
            .iter()
            .find(|(_, config)| config["type"] == "audience")
            .unwrap()
            .0;
        host.invoke("saveCapturePreset", vec![path, json!({
            "id": "test-stream", "title": "Local stream", "sourceScreenId": screen,
            "width": 64, "height": 36, "fps": 10, "bitrateKbps": 1000,
            "streamUrl": url, "streamKey": key, "saveLocalCopy": true, "outputDirectory": local,
        }), snapshot["revision"].clone()]).unwrap();
    });
    let workspace =
        app.host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
    let snapshot = app.snapshot();
    assert!(!snapshot.to_string().contains(key));
    assert!(app
        .host
        .invoke("readCaptureStreamKey", vec![workspace.clone(), json!(7)])
        .is_err());
    assert_eq!(
        app.host
            .invoke(
                "readCaptureStreamKey",
                vec![workspace.clone(), json!("test-stream")]
            )
            .unwrap(),
        key
    );
    let screen = snapshot["recordingPresets"][0]["capture"]["sourceScreenId"].clone();
    let mut visual = app.visual(cx);
    click(&mut visual, "document-0");
    app.wait(cx, |app, cx| {
        app.visual(cx).debug_bounds("cue-thumbnail-0").is_some()
    });
    click(&mut visual, "cue-thumbnail-0");
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| {
        call(app, "getOutputContent", vec![screen.clone()])["presentationThemeSlide"].is_object()
    });
    let received = files.0.join("received.flv");
    let mut receiver = std::process::Command::new("ffmpeg");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 1 << 27;
        receiver.creation_flags(CREATE_NO_WINDOW);
    }
    let mut receiver = receiver
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-listen",
            "1",
            "-timeout",
            "8",
            "-i",
        ])
        .arg(format!("{url}/{key}"))
        .args(["-c", "copy"])
        .arg(&received)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let stream =
        crate::output::capture::start(&app.host, workspace.as_str().unwrap(), "test-stream");
    if stream.is_err() {
        let _ = receiver.kill();
        let _ = receiver.wait();
    }
    let stream = stream.unwrap();
    assert_eq!(stream["filePath"], url);
    let saved = Path::new(stream["localCopyPath"].as_str().unwrap());
    assert!(saved.starts_with(&local));
    app.wait(cx, |app, _| {
        let status = call(app, "getCaptureStatus", vec![]);
        !status["error"].is_null() || status["framesWritten"].as_u64().unwrap_or_default() >= 50
    });
    call(&app, "stopCapture", vec![]);
    let deadline = Instant::now() + Duration::from_secs(8);
    while receiver.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    if receiver.try_wait().unwrap().is_none() {
        let _ = receiver.kill();
    }
    let log = receiver.wait_with_output().unwrap();
    let stopped = call(&app, "getCaptureStatus", vec![]);
    assert!(
        stopped["error"].is_null(),
        "{stopped} / {:?}",
        String::from_utf8_lossy(&log.stderr)
    );
    for path in [saved, &received] {
        assert_eq!(recorded_codecs(path), ["h264", "aac"]);
    }
}

#[gpui::test]
fn preview_freeze_holds_recorded_output_while_cues_change_and_clear(cx: &mut TestAppContext) {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/gpui-output-freeze.json"
    ))
    .unwrap();
    let files = support::Folder::new();
    let mut app = Scenario::new(cx, true, |host| {
        seed(host);
        let settings = host.invoke("getSettings", vec![]).unwrap();
        let path = settings["presenterOrbitWorkspacePath"].clone();
        let snapshot = host
            .invoke("readWorkspaceSnapshot", vec![path.clone()])
            .unwrap();
        let item = &snapshot["workspace"]["library"][0];
        let mut slides = item["slides"].as_array().unwrap().clone();
        for (slide, color) in slides
            .iter_mut()
            .zip(fixture["backgrounds"].as_array().unwrap())
        {
            slide["background"] = json!(color);
            slide["backgroundEnabled"] = json!(true);
            slide["layers"] = json!([]);
            slide.as_object_mut().unwrap().remove("primaryTextLayerId");
            slide["text"] = json!("");
            slide["content"] = json!("");
        }
        host.invoke(
            "mutatePresentationLibrary",
            vec![
                path.clone(),
                json!({"type":"mutateItem","itemId":item["id"],"operation":{
                    "type":"setSlideDocument","title":item["title"],"slides":slides
                }}),
                snapshot["revision"].clone(),
            ],
        )
        .unwrap();
        let snapshot = host
            .invoke("readWorkspaceSnapshot", vec![path.clone()])
            .unwrap();
        let screen = snapshot["workspace"]["screenConfig"]
            .as_object()
            .unwrap()
            .iter()
            .find(|(_, config)| config["type"] == "audience")
            .unwrap()
            .0;
        host.invoke(
            "saveCapturePreset",
            vec![
                path,
                json!({
                    "id":"freeze", "title":"Freeze flow", "sourceScreenId":screen,
                    "width":640, "height":360, "fps":30, "bitrateKbps":4000,
                    "audioBitrateKbps":128, "codec":"h264", "outputDirectory":files.0
                }),
                snapshot["revision"].clone(),
            ],
        )
        .unwrap();
    });
    let runtime = app.runtime(cx);
    let mut visual = app.visual(cx);
    let chooser = visual.debug_bounds("preview-screen-controls").unwrap();
    assert!(visual.debug_bounds("preview-clear-logo").is_none());
    assert!(visual.debug_bounds("cue-clear-all-live").is_none());
    context(&mut visual, "cue-clear-all");
    assert!(visual.debug_bounds("menu-item-Clear to Logo").is_none());
    assert!(visual
        .debug_bounds("menu-item-Configure clear groups")
        .is_some());
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    let freeze = visual.debug_bounds("preview-freeze").unwrap();
    assert!(chooser.size.width > freeze.size.width);
    let sidebar = visual.debug_bounds("region-right").unwrap();
    assert!((f32::from(sidebar.right() - freeze.right())).abs() <= 1.);
    click(&mut visual, "document-0");
    app.wait(cx, |app, cx| {
        app.visual(cx).debug_bounds("cue-thumbnail-1").is_some()
    });
    click(&mut visual, "cue-thumbnail-0");
    visual.simulate_keystrokes("enter");
    let screen = cx.update(|cx| {
        crate::output::view::screens(runtime.output.read(cx).snapshot.as_ref().unwrap())[0]
            .0
            .clone()
    });
    app.wait(cx, |app, _| {
        call(app, "getOutputContent", vec![json!(screen)])["presentationThemeSlide"]["background"]
            == fixture["backgrounds"][0]
    });
    let preset = json!({"preset":{"id":"freeze","title":"Freeze flow","sourceScreenId":screen,
        "width":640,"height":360,"fps":30,"bitrateKbps":4000,"outputDirectory":files.0}});
    click(&mut visual, "tool-live");
    assert!(visual.debug_bounds("menu-item-Capture settings").is_some());
    click(&mut visual, "menu-item-Start capture");
    app.wait(cx, |app, _| frames(app) >= 30);
    let recording = call(&app, "getCaptureStatus", vec![]);
    let warmup = recording["framesWritten"].as_u64().unwrap();
    app.wait(cx, |app, _| frames(app) >= warmup + 60);
    let sample = call(&app, "getCaptureStatus", vec![]);
    let missed =
        sample["droppedFrames"].as_u64().unwrap() - recording["droppedFrames"].as_u64().unwrap();
    assert!(
        missed < 30,
        "Missed {missed} frames on a stable 360p30 slide"
    );
    click(&mut visual, "preview-freeze");
    app.wait(cx, |app, _| {
        call(app, "getOutputContent", vec![json!(screen)])["outputFrozen"] == true
    });
    assert_eq!(call(&app, "getNdiStatus", vec![])["frozen"], true);
    let held_start = frames(&app);
    click(&mut visual, "cue-thumbnail-1");
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| {
        call(app, "getOutputContent", vec![json!(screen)])["presentationThemeSlide"]["background"]
            == fixture["backgrounds"][1]
    });
    let preview = app.host.render_output_bgra_frame(&screen, 64, 36).unwrap();
    assert_eq!(
        &preview.pixels[(18 * 64 + 32) * 4..(18 * 64 + 32) * 4 + 4],
        &[255, 0, 0, 255]
    );
    assert!(visual.debug_bounds("cue-clear-all-live").is_some());
    click(&mut visual, "cue-clear-all");
    app.wait(cx, |app, cx| {
        call(app, "getOutputContent", vec![json!(screen)])["presentationThemeSlide"].is_null()
            && app.visual(cx).debug_bounds("cue-clear-all-live").is_none()
    });
    click(&mut visual, "cue-thumbnail-1");
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| {
        call(app, "getOutputContent", vec![json!(screen)])["presentationThemeSlide"]["background"]
            == fixture["backgrounds"][1]
    });
    app.wait(cx, |app, _| frames(app) >= held_start + 5);
    let held_end = frames(&app);
    let accepted = call(
        &app,
        "updateOutputScene",
        vec![
            json!({"version":2,"kind":"patch","sessionId":"freeze-validation","clientSequence":1,
        "baseRevision":9_007_199_254_740_991_u64,"patch":{}}),
        ],
    );
    for value in [json!(null), json!("true"), json!(1)] {
        let mut invalid = accepted["snapshot"].clone();
        invalid["outputFrozen"] = value;
        assert!(crate::state::runtime::output_call(&app.host,"updateOutputScene",vec![json!({"version":2,"kind":"full",
            "sessionId":"invalid-freeze","clientSequence":1,"baseRevision":accepted["revision"],"snapshot":invalid})]).is_err());
    }
    click(&mut visual, "preview-freeze");
    app.wait(cx, |app, _| {
        call(app, "getOutputContent", vec![json!(screen)])["outputFrozen"] == false
    });
    assert_eq!(call(&app, "getNdiStatus", vec![])["frozen"], false);
    let resumed_start = frames(&app);
    app.wait(cx, |app, _| frames(app) >= resumed_start + 5);
    let resumed_end = frames(&app);
    app.wait(cx, |_, cx| {
        cx.update(|cx| runtime.capture.read(cx).active())
    });
    let mut settings = capture_settings_window(runtime.clone(), cx);
    click(&mut settings, "button-capture-stop");
    app.wait(cx, |app, _| {
        let status = call(app, "getCaptureStatus", vec![]);
        status["active"] == false && status["finalizing"] == false
    });
    let stopped = call(&app, "getCaptureStatus", vec![]);
    assert!(stopped["error"].is_null(), "{stopped}");
    assert!(settings
        .debug_bounds("button-capture-stop-confirm")
        .is_none());
    let path = Path::new(recording["filePath"].as_str().unwrap());
    let red = recorded_pixel(path, 0.);
    assert!(red[2] > 220 && red[0] < 30, "{red:?}");
    let held = recorded_pixel(path, (held_start + held_end) as f64 / 60.);
    assert!(held[2] > 220 && held[0] < 30, "{held:?}");
    let resumed = recorded_pixel(path, (resumed_start + resumed_end) as f64 / 60.);
    assert!(resumed[0] > 220 && resumed[2] < 30, "{resumed:?}");
    let mut invalid = preset.clone();
    invalid["preset"]["codec"] = json!("av1");
    invalid["preset"]["container"] = json!("mov");
    let error =
        crate::state::runtime::output_call(&app.host, "startCaptureResolved", vec![invalid])
            .unwrap_err();
    assert!(error.contains("AV1 requires an MP4 recording"), "{error}");
    let available = crate::output::capture::optional_codecs(&app.host).unwrap();
    for codec in [
        orbit_host::CaptureCodec::Av1,
        orbit_host::CaptureCodec::Av1Nvenc,
    ] {
        if !available.contains(&codec) {
            continue;
        }
        let mut preset = preset.clone();
        preset["preset"]["codec"] = json!(codec);
        let status = call(&app, "startCaptureResolved", vec![preset]);
        app.wait(cx, |app, _| {
            let status = call(app, "getCaptureStatus", vec![]);
            !status["error"].is_null() || frames(app) >= 12
        });
        let stopped = call(&app, "stopCapture", vec![]);
        assert!(stopped["error"].is_null(), "{codec:?}: {stopped}");
        assert_eq!(
            recorded_codecs(Path::new(status["filePath"].as_str().unwrap())),
            ["av1", "aac"]
        );
    }
    click(&mut visual, "preview-freeze");
    app.wait(cx, |app, _| {
        call(app, "getOutputContent", vec![json!(screen)])["outputFrozen"] == true
    });
    let error = crate::state::runtime::output_call(&app.host, "startCaptureResolved", vec![preset])
        .unwrap_err();
    assert!(error.contains("Resume output"), "{error}");
    app.restart(cx);
    assert!(app.snapshot().get("outputFrozen").is_none());
    let runtime = app.runtime(cx);
    assert_eq!(
        cx.update(|cx| runtime.output.read(cx).live["outputFrozen"].clone()),
        false
    );
}
