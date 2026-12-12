use gpui::TestAppContext;
use serde_json::{json, Value};

use super::support::{Folder, Scenario};

#[gpui::test]
fn propresenter_media_reaches_preview_after_reloading_the_active_workspace(
    cx: &mut TestAppContext,
) {
    let mut app = Scenario::new(cx, false, |_| {});
    let runtime = app.runtime(cx);
    app.wait(cx, |_, cx| {
        cx.update(|cx| runtime.output.read(cx).snapshot.is_some())
    });

    let source = Folder::new();
    for folder in ["Libraries", "Playlists", "Media/Assets"] {
        std::fs::create_dir_all(source.0.join(folder)).unwrap();
    }
    std::fs::write(
        source.0.join("Playlists/Media"),
        include_bytes!(
            "../../../../tests/fixtures/propresenter/authentic-thumbnail-position-21.playlist"
        ),
    )
    .unwrap();
    std::fs::write(
        source
            .0
            .join("Media/Assets/ssstwitter.com_1688046208928.mp4"),
        include_bytes!("../../../../tests/fixtures/propresenter/orbit-int12-video.mp4"),
    )
    .unwrap();
    let imported = app
        .host
        .invoke(
            "selectProPresenterWorkspace",
            vec![
                json!(source.0),
                json!({"libraries":[],"categories":["media"]}),
            ],
        )
        .unwrap();
    let id = imported["workspace"]["media"][0]["id"].as_str().unwrap();
    let path = &imported["workspace"]["workspacePath"];
    let loaded = app
        .host
        .invoke("loadWorkspace", vec![path.clone()])
        .unwrap();
    let snapshot = crate::collections::model::Snapshot::parse(&loaded["workspace"]).unwrap();
    cx.update(|cx| {
        assert_eq!(json!(runtime.content.read(cx).workspace_path), *path);
        runtime.load_workspace(snapshot, cx);
    });
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime
                .output
                .read(cx)
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| {
                    snapshot["media"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|asset| asset["id"] == id)
                })
        })
    });
}

#[gpui::test]
fn propresenter_import_warns_about_unsupported_media_and_keeps_playable_assets(
    cx: &mut TestAppContext,
) {
    let app = Scenario::new(cx, false, |_| {});
    let source = Folder::new();
    let library = source.0.join("Libraries/Fixture");
    let assets = source.0.join("Media/Assets");
    std::fs::create_dir_all(&library).unwrap();
    std::fs::create_dir_all(&assets).unwrap();
    let mut presentation =
        include_bytes!("../../../../tests/fixtures/propresenter/media.pro").to_vec();
    for (original, relative) in [
        ("file:///C:/Corpus/logo.png", "Media/Assets/line-004.json"),
        (
            "file:///C:/Corpus/background.mp4",
            "Media/Assets/test-background.mp4",
        ),
    ] {
        assert_eq!(original.len(), relative.len());
        let mut start = 0;
        while let Some(index) = presentation[start..]
            .windows(original.len())
            .position(|window| window == original.as_bytes())
        {
            let offset = start + index;
            start = offset + original.len();
            presentation[offset..start].copy_from_slice(relative.as_bytes());
        }
        assert!(start > 0);
    }
    let note = message(
        1,
        br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}\f0\fs48\li400\fi600\ri800 Speaker \b note\b0\par\li1200\fi-200\ri400 Next line}",
    );
    let action = message(23, &message(2, &message(2, &note)));
    presentation.extend(message(13, &message(10, &action)));
    std::fs::write(library.join("media.pro"), presentation).unwrap();
    std::fs::write(
        assets.join("line-004.json"),
        br#"{"v":"5.7.4","fr":30,"layers":[]}"#,
    )
    .unwrap();
    let video = include_bytes!("../../../../tests/fixtures/propresenter/orbit-int12-video.mp4");
    std::fs::write(assets.join("test-background.mp4"), video).unwrap();
    let legacy = assets.join("legacy-loop.mp4");
    std::fs::write(&legacy, video).unwrap();
    let url = |path: &std::path::Path| url::Url::from_file_path(path).unwrap().to_string();
    let mut transport = fixed64(1, 1.);
    transport.extend([96, 2, 112, 3]); // TransportProperties.playback_behavior and times_to_loop.
    let mut properties = vec![40, 1]; // VideoProperties.soft_loop.
    properties.extend(fixed64(6, 0.25));
    let mut modern_video = message(3, &transport);
    modern_video.extend(message(4, &properties));
    let video_action = |path: &std::path::Path, video: &[u8], legacy: &[u8]| {
        let mut element = message(2, &message(1, url(path).as_bytes()));
        element.extend(message(6, video));
        let mut media = message(5, &element);
        media.extend(message(7, legacy));
        let mut action = vec![48, 1, 72, 2]; // Action.is_enabled and action_type (media).
        action.extend(message(20, &media));
        action
    };
    let modern = video_action(&assets.join("test-background.mp4"), &modern_video, &[]);
    let mut legacy_options = vec![8, 3, 40, 1]; // Action.Media.VideoType playback_behavior and soft_loop.
    legacy_options.extend(fixed64(3, 7.5));
    legacy_options.extend(fixed64(6, 0.75));
    let legacy_action = video_action(&legacy, &[], &legacy_options);
    let mut playlist = message(2, b"Loops");
    playlist.extend([24, 1]);
    for (name, action) in [("Counted loop", &modern), ("Timed loop", &legacy_action)] {
        let mut cue = message(2, name.as_bytes());
        cue.extend(message(10, action));
        playlist.extend(message(8, &cue));
    }
    std::fs::create_dir(source.0.join("Playlists")).unwrap();
    std::fs::write(source.0.join("Playlists/Media"), message(3, &playlist)).unwrap();
    std::fs::create_dir_all(source.0.join("Configuration/Macros")).unwrap();
    let mut macro_document = message(1, &message(1, b"12345678-0000-0000-0000-000000000001"));
    macro_document.extend(message(2, b"Imported loop"));
    macro_document.extend(message(4, &modern));
    macro_document.extend(message(4, &legacy_action));
    std::fs::write(
        source.0.join("Configuration/Macros/Loop"),
        message(2, &macro_document),
    )
    .unwrap();
    let imported = app
        .host
        .invoke(
            "selectProPresenterWorkspace",
            vec![
                json!(source.0),
                json!({"libraries": ["Fixture"], "categories": ["media", "macros"]}),
            ],
        )
        .unwrap();
    let workspace = &imported["workspace"];
    assert_eq!(workspace["library"][0]["title"], "Media references");
    let note = workspace["library"][0]["slides"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(note["notes"], "Speaker note\nNext line");
    let styles = &note["notesTextStyle"]["textParagraphStyles"];
    for (index, left, first, right) in [(0, 20., 50., 40.), (1, 60., 50., 20.)] {
        let style = &styles[index];
        assert_eq!(style["textLeftIndent"].as_f64(), Some(left));
        assert_eq!(style["textFirstLineIndent"].as_f64(), Some(first - left));
        assert_eq!(style["textRightIndent"].as_f64(), Some(right));
    }
    assert!(note["notesRuns"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["text"] == "note" && r["style"]["bold"] == true));
    assert!(workspace["importWarnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|warning| warning
            .as_str()
            .is_some_and(|warning| warning.contains("unsupported media format")
                && warning.contains("line-004.json"))));
    let action = workspace["library"][0]["slides"][0]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|action| action["type"] == "media")
        .unwrap();
    let source_url = action["details"]["sourceUrl"].as_str().unwrap();
    let copied = url::Url::parse(source_url)
        .unwrap()
        .to_file_path()
        .unwrap()
        .canonicalize()
        .unwrap();
    assert!(copied.starts_with(app.workspace.0.canonicalize().unwrap()));
    assert_eq!(std::fs::read(copied).unwrap(), video);
    let asset = |name| {
        workspace["media"]
            .as_array()
            .unwrap()
            .iter()
            .find(|asset| asset["title"] == name)
            .unwrap()
    };
    let counted = &asset("Counted loop")["mediaTransport"]["loopOptions"];
    assert_eq!(counted["count"], 3);
    assert_eq!(counted["crossfadeSeconds"], 0.25);
    let timed = &asset("Timed loop")["mediaTransport"]["loopOptions"];
    assert_eq!(timed["seconds"], 7.5);
    assert_eq!(timed["crossfadeSeconds"], 0.75);
    let imported_macro = workspace["macros"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["title"] == "Imported loop")
        .expect("macro with video settings was not imported");
    assert_eq!(
        &imported_macro["actions"][1]["details"]["mediaTransport"]["loopOptions"],
        timed
    );
    let action = &imported_macro["actions"][0];
    assert_eq!(action["details"]["backgroundPlayback"], "loop");
    assert_eq!(&action["details"]["mediaTransport"]["loopOptions"], counted);
    for key in [
        "playback",
        "timesToLoop",
        "softLoop",
        "softLoopDuration",
        "endBehavior",
    ] {
        assert!(action["details"].get(key).is_none());
    }
}

#[gpui::test]
fn propresenter_import_preserves_playback_settings_for_each_prop_video(cx: &mut TestAppContext) {
    let app = Scenario::new(cx, false, |_| {});
    let source = Folder::new();
    let clip = source.0.join("Media/Assets/prop-video.mp4");
    let bytes = include_bytes!("../../../../tests/fixtures/propresenter/orbit-int12-video.mp4");
    std::fs::create_dir_all(clip.parent().unwrap()).unwrap();
    std::fs::write(&clip, bytes).unwrap();
    std::fs::create_dir(source.0.join("Libraries")).unwrap();
    std::fs::create_dir(source.0.join("Configuration")).unwrap();
    let url = url::Url::from_file_path(&clip).unwrap();
    let layer = |name: &str, transport: &[u8], video_properties: &[u8]| {
        let mut video = message(3, transport);
        video.extend(message(4, video_properties));
        let mut media = message(2, &message(1, url.as_str().as_bytes()));
        media.extend(message(6, &video));
        let mut fill = message(3, &media);
        fill.extend([32, 1]); // Fill.enable
        let mut graphics = message(2, name.as_bytes());
        graphics.extend(message(9, &fill));
        message(1, &message(1, &graphics)) // Slide.elements[].element
    };
    let mut properties = vec![32, 4, 40, 1]; // Fade to clear, Soft Loop.
    properties.extend(fixed64(6, 0.25));
    let mut timed = vec![96, 3];
    timed.extend(fixed64(13, 7.5));
    let mut base_slide = layer("Counted", &[96, 2, 112, 3], &properties);
    base_slide.extend(layer("Timed", &timed, &[32, 2]));
    base_slide.extend(layer("Continuous", &[96, 1], &[]));
    base_slide.extend(layer("Defaults", &[], &[])); // Proto3 omits Stop and Hold.
    let mut size = fixed64(1, 1920.);
    size.extend(fixed64(2, 1080.));
    base_slide.extend(message(6, &size));
    let action = message(23, &message(3, &message(1, &base_slide)));
    let mut cue = message(2, b"Video layers");
    cue.extend(message(10, &action));
    std::fs::write(source.0.join("Configuration/Props"), message(2, &cue)).unwrap();

    let imported = app
        .host
        .invoke(
            "selectProPresenterWorkspace",
            vec![
                json!(source.0),
                json!({"libraries": [], "categories": ["props"]}),
            ],
        )
        .unwrap();
    let reloaded = app
        .host
        .invoke(
            "loadWorkspace",
            vec![imported["workspace"]["workspacePath"].clone()],
        )
        .unwrap();
    let layers = reloaded["workspace"]["props"][0]["slide"]["layers"]
        .as_array()
        .unwrap();
    assert_eq!(layers.len(), 4);
    let find =
        |name: &str| &layers.iter().find(|layer| layer["name"] == name).unwrap()["propMedia"];
    let counted = find("Counted");
    assert_eq!(counted["playback"], "PLAYBACK_BEHAVIOR_LOOP_FOR_COUNT");
    assert_eq!(counted["timesToLoop"], 3);
    assert_eq!(counted["softLoop"], true);
    assert_eq!(counted["softLoopDuration"], 0.25);
    assert_eq!(counted["endBehavior"], "END_BEHAVIOR_FADE_TO_CLEAR");
    let timed = find("Timed");
    assert_eq!(timed["playback"], "PLAYBACK_BEHAVIOR_LOOP_FOR_TIME");
    assert_eq!(timed["loopTime"], 7.5);
    assert_eq!(timed["softLoop"], false);
    assert_eq!(timed["endBehavior"], "END_BEHAVIOR_STOP_ON_CLEAR");
    assert_eq!(find("Continuous")["playback"], "PLAYBACK_BEHAVIOR_LOOP");
    let defaults = find("Defaults");
    assert_eq!(defaults["playback"], "PLAYBACK_BEHAVIOR_STOP");
    assert_eq!(defaults["endBehavior"], "END_BEHAVIOR_STOP");
    for key in ["timesToLoop", "loopTime", "softLoopDuration"] {
        assert!(defaults.get(key).is_none());
    }
}

fn fixed64(tag: u8, value: f64) -> Vec<u8> {
    let mut field = vec![tag * 8 + 1];
    field.extend(value.to_le_bytes());
    field
}

fn message(tag: u8, bytes: &[u8]) -> Vec<u8> {
    let mut field = Vec::new();
    for mut value in [usize::from(tag) * 8 + 2, bytes.len()] {
        while value >= 128 {
            field.push((value as u8 & 127) | 128);
            value >>= 7;
        }
        field.push(value as u8);
    }
    field.extend(bytes);
    field
}

#[gpui::test]
fn propresenter_import_from_settings_loads_message_variables_and_shows_report(
    cx: &mut TestAppContext,
) {
    use crate::{auxiliary::AuxiliaryWindows, windows::Kind};
    use gpui::VisualTestContext;

    let mut app = Scenario::new(cx, false, |_| {});
    let source = Folder::new();
    std::fs::create_dir_all(source.0.join("Libraries/Fixture")).unwrap();
    std::fs::create_dir(source.0.join("Configuration")).unwrap();
    let message_id = "00000000-0000-0000-0000-000000000001";
    let token_id = "ab123456-0000-0000-0000-000000000002";
    let clock_id = "ab123456-0000-0000-0000-000000000003";
    let timer_id = "ab123456-0000-0000-0000-000000000004";
    let mut audience_message = message(1, &message(1, message_id.as_bytes()));
    audience_message.extend(message(2, b"Welcome"));
    let text = format!("${{{token_id}}}, welcome! Price: $20. ${{{clock_id}}} ${{{timer_id}}}");
    audience_message.extend(message(10, text.as_bytes()));
    let mut token = message(1, &message(1, token_id.as_bytes()));
    token.extend(message(2, &message(1, b"Guest")));
    audience_message.extend(message(11, &token));
    let mut token_value = message(1, &message(1, token_id.to_ascii_uppercase().as_bytes()));
    token_value.extend(message(2, &message(1, b"Jamie")));
    token_value.extend(message(5, b"Old name"));
    audience_message.extend(message(12, &token_value));
    let clock_uuid = message(1, clock_id.to_ascii_uppercase().as_bytes());
    let mut clock = message(1, &clock_uuid);
    clock.extend(message(4, &[]));
    audience_message.extend(message(11, &clock));
    let mut clock_value = message(1, &clock_uuid);
    clock_value.extend(message(4, &message(1, &[16, 2, 24, 3, 32, 1])));
    clock_value.extend(message(5, b"System Clock"));
    audience_message.extend(message(12, &clock_value));
    let timer_uuid = message(1, timer_id.as_bytes());
    let mut timer = message(1, &timer_uuid);
    let mut definition = message(1, b"Game Timer");
    definition.extend(message(2, &message(1, b"missing-global-timer")));
    timer.extend(message(3, &definition));
    audience_message.extend(message(11, &timer));
    let mut duration = vec![9]; // Timer.Configuration.countdown.duration, fixed64.
    duration.extend(900_f64.to_le_bytes());
    let mut settings = message(1, &message(1, &duration));
    settings.extend(message(2, &[8, 2, 16, 2, 24, 2]));
    let mut timer_value = message(1, &timer_uuid);
    timer_value.extend(message(3, &settings));
    audience_message.extend(message(12, &timer_value));
    let mut second_message = message(1, &message(1, b"00000000-0000-0000-0000-000000000005"));
    second_message.extend(message(2, b"Second message"));
    second_message.extend(message(10, b"Another message"));
    let mut messages = message(2, &audience_message);
    messages.extend(message(2, &second_message));
    std::fs::write(source.0.join("Configuration/Messages"), messages).unwrap();

    let runtime = app.runtime(cx);
    app.wait(cx, |_, cx| {
        cx.update(|cx| !runtime.content.read(cx).workspace_path.is_empty())
    });
    let window = cx.update(|cx| {
        AuxiliaryWindows::show(cx, Kind::Settings).unwrap();
        let (window, settings) = AuxiliaryWindows::opened_settings(cx).unwrap();
        settings.update(cx, |settings, cx| {
            settings.select("import", cx);
            settings.scan_pro_import(source.0.to_str(), cx);
        });
        window
    });
    app.wait(cx, |_, cx| {
        VisualTestContext::from_window(window, cx)
            .debug_bounds("button-pro-import-run")
            .is_some()
    });
    super::support::click(
        &mut VisualTestContext::from_window(window, cx),
        "button-pro-import-run",
    );
    app.wait(cx, |app, cx| {
        app.visual(cx)
            .debug_bounds("button-pro-import-done")
            .is_some()
    });
    cx.update(|cx| {
        assert!(AuxiliaryWindows::opened_settings(cx).is_none());
        assert_eq!(
            runtime.content.read(cx).workspace["messages"][0]["id"],
            message_id
        );
    });
    let imported = app.snapshot();
    let entry = &imported["messages"][0];
    assert_eq!(
        entry["text"],
        "{Guest}, welcome! Price: $20. {System Clock} {Game Timer}"
    );
    assert_eq!(
        entry["tokens"],
        json!([
            {"id":token_id, "name":"Guest", "type":"text"},
            {"id":clock_id.to_ascii_uppercase(), "name":"System Clock", "type":"clock",
             "dateFormat":"short-month", "timeFormat":"seconds-zone-short", "use24Hour":true},
            {"id":timer_id, "name":"Game Timer", "type":"timer", "timer":{
                "id":timer_id, "name":"Game Timer", "type":"countdown", "durationSeconds":900.0,
                "allowsOverrun":false,
                "format":{"hour":"long", "minute":"long", "second":"long", "millisecond":"none"}
            }}
        ])
    );
    assert_eq!(entry["tokenValues"], json!({"Guest":"Jamie"}));

    let mut visual = app.visual(cx);
    super::support::click(&mut visual, "button-pro-import-done");
    super::support::click(&mut visual, "utility-tabs-3");
    super::support::click(&mut visual, &format!("message-{message_id}"));
    let create = visual.debug_bounds("button-message-create").unwrap();
    let drag = |visual: &mut VisualTestContext, divider, delta| {
        let from = visual.debug_bounds(divider).unwrap().center();
        let to = gpui::point(from.x, from.y + gpui::px(delta));
        visual.simulate_mouse_down(from, gpui::MouseButton::Left, Default::default());
        for _ in 0..2 {
            visual.simulate_mouse_move(to, Some(gpui::MouseButton::Left), Default::default());
        }
        visual.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
        visual.run_until_parked();
    };
    drag(&mut visual, "message-details-resize-top", -80.);
    assert_eq!(visual.debug_bounds("button-message-create"), Some(create));
    let short = visual.debug_bounds("button-message-picker").unwrap();
    super::support::click(&mut visual, "button-message-picker");
    super::support::click(&mut visual, "menu-item-Second message");
    let long = visual.debug_bounds("button-message-picker").unwrap();
    assert!(short.size.width < long.size.width && long.right() < create.left());
    assert!(visual
        .debug_bounds("message-field-tokens.2.timer.durationSeconds")
        .is_none());
    super::support::click(&mut visual, "button-message-picker");
    super::support::click(&mut visual, "menu-item-Welcome");
    assert!(visual
        .debug_bounds("message-field-tokens.2.timer.durationSeconds")
        .is_some());
    let details = visual.debug_bounds("message-detail-scroll").unwrap();
    visual.simulate_event(gpui::ScrollEvent {
        position: details.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-1200.))),
        modifiers: Default::default(),
        touch_phase: Default::default(),
        source: Default::default(),
    });
    super::support::click(&mut visual, "button-message-timer-unit-2-hour");
    super::support::click(&mut visual, "menu-item-Hide zero; no leading zero");
    assert!(visual
        .debug_bounds("menu-item-Hide zero; no leading zero")
        .is_none());
    drag(&mut visual, "message-details-resize-bottom", 80.);
    let restored_height = visual
        .debug_bounds("message-list-viewport")
        .unwrap()
        .size
        .height;
    let path = crate::layout::layout_path(&app.host.path().app_data_dir().unwrap());
    let wait_for_saved_height = |app: &mut Scenario, cx: &mut TestAppContext, height| {
        app.wait(cx, |_, _| {
            crate::layout::load(&path, crate::layout::viewport_or_fallback(1440., 920.))
                .message_list_height
                == Some(height)
        });
    };
    wait_for_saved_height(&mut app, cx, f32::from(restored_height));
    app.restart(cx);
    let mut visual = app.visual(cx);
    super::support::click(&mut visual, "utility-tabs-3");
    assert_eq!(
        visual
            .debug_bounds("message-list-viewport")
            .unwrap()
            .size
            .height,
        restored_height
    );
    drag(&mut visual, "message-details-resize-top", -100.);
    wait_for_saved_height(&mut app, cx, 0.);
    app.restart(cx);
    let mut visual = app.visual(cx);
    super::support::click(&mut visual, "utility-tabs-3");
    assert!(visual.debug_bounds("button-message-picker").is_some());
    assert!(visual.debug_bounds("message-list-viewport").is_none());
}

#[gpui::test]
fn propresenter_settings_import_capture_presets(cx: &mut TestAppContext) {
    let app = Scenario::new(cx, false, |_| {});
    let fixture = Folder::new();
    std::fs::create_dir(fixture.0.join("Libraries")).unwrap();
    let disk_id = b"44da8022-c269-4325-867d-8ca19d9be512";
    let screen_id = b"ba633555-8208-49c7-8cb5-41aab39843d2";
    let screen_uuid = message(1, screen_id);
    let mut screen = message(1, b"Imported stage");
    screen.extend([16, 2]);
    screen.extend(message(7, &screen_uuid));
    let mut stream = message(2, &message(1, &screen_uuid));
    // ProRes 422 LT, 64x36, 29.97 fps and 128 kbit/s AAC.
    stream.extend(message(3, &[8, 4, 16, 64, 24, 36, 40, 3, 56, 128, 232, 7]));
    let url = url::Url::from_directory_path(&fixture.0).unwrap();
    let mut location = message(1, url.as_str().as_bytes());
    // The portable Videos subdirectory is unavailable, but the saved absolute directory exists.
    let mut local_path = vec![8, 7];
    local_path.extend(message(2, uuid::Uuid::new_v4().to_string().as_bytes()));
    location.extend(message(4, &local_path));
    let mut disk = message(1, &location);
    disk.extend([16, 1]);
    let mut disk_stream = stream.clone();
    disk_stream.extend(message(4, &message(1, &disk)));
    disk_stream.extend(message(5, &[16, 1]));
    disk_stream.extend(message(5, &[8, 1, 16, 0]));
    disk_stream.extend([48, 1]);
    let mut preset = message(1, &message(1, disk_id));
    preset.extend(message(2, b"Stage archive"));
    preset.extend(message(3, &disk_stream));
    let mut rtmp = message(1, b"rtmp://example.invalid/live");
    rtmp.extend(message(2, b"fixture-stream-secret"));
    stream.extend(message(4, &message(2, &rtmp)));
    let mut stream_preset = message(2, b"Stream");
    stream_preset.extend(message(3, &stream));
    let mut settings = message(3, &message(1, &message(1, disk_id)));
    settings.extend(message(2, &preset));
    settings.extend(message(2, &stream_preset));
    let mut workspace = message(1, &screen);
    workspace.extend(message(9, &settings));
    std::fs::write(fixture.0.join("Workspace"), workspace).unwrap();

    let path =
        app.host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
    let result = app
        .host
        .invoke(
            "selectProPresenterWorkspace",
            vec![
                json!(fixture.0),
                json!({"libraries":[], "categories":["settings"]}),
            ],
        )
        .unwrap();
    assert!(!result.to_string().contains("fixture-stream-secret"));
    let imported = app
        .host
        .invoke("readWorkspaceSnapshot", vec![path])
        .unwrap();
    let presets = imported["workspace"]["recordingPresets"]
        .as_array()
        .unwrap();
    let disk = presets
        .iter()
        .find(|preset| preset["title"] == "Stage archive")
        .unwrap();
    assert_eq!(disk["active"], true);
    let capture = &disk["capture"];
    assert_eq!(capture["sourceScreenId"], "stage-1");
    assert_eq!(capture["codec"], "pro-res-lt");
    assert_eq!(capture["fps"], 30);
    assert_eq!(capture["ntsc"], true);
    assert_eq!(capture["audioBitrateKbps"], 128);
    assert_eq!(capture["audioMap"], json!([[2], [1]]));
    assert_eq!(capture["container"], "mov");
    let stream = presets
        .iter()
        .find(|preset| preset["title"] == "Stream")
        .unwrap();
    assert!(stream["capture"].is_null());
    assert_eq!(
        stream["captureDraft"]["streamUrl"],
        "rtmp://example.invalid/live"
    );
    assert!(!imported.to_string().contains("fixture-stream-secret"));
}

#[gpui::test]
fn propresenter22_imports_a_database_workspace(cx: &mut TestAppContext) {
    let app = Scenario::new(cx, false, |_| {});
    let fixture = Folder::new();
    let sunday = fixture.0.join("00000000-0000-0000-0000-000000000001");
    let rehearsal = fixture.0.join("00000000-0000-0000-0000-000000000002");
    let store = sunday.join("DocumentStore");
    let assets = sunday.join("Media/Assets");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::create_dir_all(&assets).unwrap();
    let database = store.join("workspace-v1.sqlite3");
    let bytes = include_bytes!("../../../../tests/fixtures/propresenter/workspace-v22.sqlite3");
    std::fs::write(&database, bytes).unwrap();
    seed_prop_content_sticker(&assets);
    assert!(std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=s=16x16:d=0.1",
            "-f",
            "lavfi",
            "-i",
            "anullsrc",
            "-shortest",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac"
        ])
        .arg(assets.join("audio-from-video.mp4"))
        .status()
        .unwrap()
        .success());
    std::fs::write(
        assets.join("orbit-int12-image.png"),
        include_bytes!("../../../../tests/fixtures/propresenter/orbit-int12-image.png"),
    )
    .unwrap();
    let registry = fixture.0.join("registry-v1.sqlite3");
    std::fs::write(
        &registry,
        include_bytes!("../../../../tests/fixtures/propresenter/registry-v1.sqlite3"),
    )
    .unwrap();
    let rehearsal_store = rehearsal.join("DocumentStore");
    std::fs::create_dir_all(&rehearsal_store).unwrap();
    std::fs::write(rehearsal_store.join("workspace-v1.sqlite3"), bytes).unwrap();
    assert!(app
        .host
        .invoke("listProPresenterWorkspaces", vec![json!(true)])
        .is_err());
    assert!(app
        .host
        .invoke("scanProPresenterWorkspace", vec![json!("")])
        .is_err());
    let workspaces = app
        .host
        .invoke("listProPresenterWorkspaces", vec![json!(fixture.0)])
        .unwrap();
    assert_eq!(
        workspaces,
        json!([
            { "title": "Rehearsal", "path": rehearsal },
            { "title": "Sunday Service", "path": sunday }
        ])
    );
    let scan = app
        .host
        .invoke(
            "scanProPresenterWorkspace",
            vec![workspaces[1]["path"].clone()],
        )
        .unwrap();
    let inventory = &scan["inventory"];
    assert_eq!(inventory["libraries"][0]["title"], "Empty");
    assert_eq!(inventory["libraries"][1]["title"], "Fixture");
    let presentation = &inventory["libraries"][1]["presentations"][0]["id"];

    let workspace_path = seed_stale_grouped_canvas(&app);

    let result = app
        .host
        .invoke(
            "selectProPresenterWorkspace",
            vec![
                scan["path"].clone(),
                json!({
                    "libraries": ["Empty", "Fixture"],
                    "categories": ["playlists", "timers", "themes", "stageLayouts", "media",
                        "settings", "masks", "messages", "props", "presets"],
                    "items": {"presentations": [presentation]}
                }),
            ],
        )
        .unwrap();
    let reopened = app
        .host
        .invoke("loadWorkspace", vec![workspace_path])
        .unwrap();
    let machine_screen = &reopened["settings"]["screenConfig"]["audience-1"];
    assert_eq!(machine_screen["outputLayout"]["mode"], "grouped");
    assert_eq!(
        machine_screen["canvasSize"],
        json!({"width":3840,"height":1080})
    );
    let workspace = &result["workspace"];
    let item = &workspace["library"][0];
    assert_eq!(item["title"], "Fixture presentation");
    let slides = item["slides"].as_array().unwrap();
    assert_eq!(slides.len(), 2);
    assert_eq!(slides[0]["name"], "First cue");
    assert!(slides[0].to_string().contains("First line"));
    assert!(slides[1].to_string().contains("Second line"));
    assert_eq!(slides[1]["disabled"], true);
    let media = slides[0]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|action| action["type"] == "media")
        .expect("The first cue retains its media action.");
    let copied = url::Url::parse(
        media["details"]["sourceUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("The media action lost its source URL: {media:?}")),
    )
    .unwrap()
    .to_file_path()
    .unwrap()
    .canonicalize()
    .unwrap();
    assert!(
        copied.starts_with(app.workspace.0.canonicalize().unwrap()),
        "{copied:?}"
    );
    assert_eq!(
        std::fs::read(copied).unwrap(),
        std::fs::read(assets.join("orbit-int12-image.png")).unwrap(),
    );
    let media_libraries = reopened["workspace"]["mediaLibraries"].as_array().unwrap();
    let graphics = media_libraries
        .iter()
        .find(|bin| bin["title"] == "Graphics")
        .unwrap();
    let walk_in = media_libraries
        .iter()
        .find(|bin| bin["title"] == "Walk-in")
        .unwrap();
    assert_eq!(walk_in["parentId"], graphics["id"]);
    let media = reopened["workspace"]["media"].as_array().unwrap();
    assert_eq!(media.len(), 4);
    let missing = media
        .iter()
        .find(|item| item["title"] == "Missing countdown")
        .unwrap();
    assert_eq!(missing["missing"], true);
    let report = crate::settings::report_from(workspace);
    assert_eq!(report.missing.len(), 1);
    assert!(report.missing[0].ends_with("countdown (missing).mp4"));
    assert!(report
        .groups
        .iter()
        .all(|group| !group.reason.contains("countdown (missing).mp4")));
    for (item, title) in media
        .iter()
        .filter(|item| item["type"] == "image")
        .zip(["Migrated background", "New background"])
    {
        assert_eq!(item["title"], title);
        assert_eq!(item["libraryId"], walk_in["id"]);
        assert_ne!(item["missing"], true);
    }
    let audio = media
        .iter()
        .find(|item| item["title"] == "Audio from video")
        .unwrap();
    assert_eq!(audio["type"], "audio");
    assert_eq!(audio["libraryId"], "default-audio");
    assert_eq!(workspace["playlist"][1]["items"][0]["itemId"], item["id"]);
    assert_eq!(workspace["playlist"][0]["title"], "Services");
    assert_eq!(workspace["playlist"][0]["parentId"], "");
    assert_eq!(
        workspace["playlist"][1]["parentId"],
        workspace["playlist"][0]["id"]
    );
    assert_eq!(
        workspace["countdownTimers"][0]["durationSeconds"].as_f64(),
        Some(300.0)
    );
    assert_eq!(workspace["stats"]["importedStageLayoutCount"], 1);
    assert!(workspace["stageLayouts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|layout| layout["title"] == "Fixture stage"));
    assert_eq!(workspace["stats"]["importedThemeCount"], 1);
    let theme = workspace["themes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|theme| theme["title"] == "Fixture Design")
        .unwrap();
    let theme_layers = &theme["slides"];
    let children = &theme_layers[0]["layers"][0]["textReveal"]["children"];
    assert_eq!(children[0]["step"], 1);
    assert_eq!(children[1]["step"], 2);
    for slide in &theme_layers.as_array().unwrap()[..2] {
        let style = &slide["layers"][0]["textStyle"];
        assert_eq!(style["textFillMode"], "Text Gradient");
        assert!(style["textGradientStart"]
            .as_str()
            .is_some_and(|color| color.trim_start_matches('#').eq_ignore_ascii_case("ffffff")));
        assert!(style["textGradientEnd"]
            .as_str()
            .is_some_and(|color| color.trim_start_matches('#').eq_ignore_ascii_case("00ffff")));
    }
    assert_imported_text_reveals(&theme_layers.as_array().unwrap()[3..9]);
    let imported_layers = &theme_layers[9]["layers"];
    assert_eq!(
        imported_layers[0]["textStyle"]["linkedTextSource"],
        "Slide Timer"
    );
    assert_eq!(imported_layers[1]["fillType"], "video-input");
    assert_eq!(
        imported_layers[1]["videoInputId"],
        workspace["videoInputs"][0]["id"]
    );
    assert!(imported_layers[1]["videoInputId"].is_string());
    assert_eq!(imported_layers[2]["mediaType"], "image");
    let sticker = url::Url::parse(imported_layers[2]["mediaUrl"].as_str().unwrap())
        .unwrap()
        .to_file_path()
        .unwrap();
    assert!(sticker
        .canonicalize()
        .unwrap()
        .starts_with(app.workspace.0.canonicalize().unwrap()));
    use image::AnimationDecoder;
    let png = image::codecs::png::PngDecoder::new(std::io::BufReader::new(
        std::fs::File::open(sticker).unwrap(),
    ))
    .unwrap();
    let frames = png.apng().unwrap().into_frames().collect_frames().unwrap();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].buffer().dimensions(), (2, 2));
    assert_eq!(frames[0].buffer().get_pixel(0, 0).0, [255, 0, 0, 160]);
    assert_eq!(frames[1].buffer().get_pixel(0, 0).0, [0, 255, 0, 80]);
    assert_eq!(frames[1].delay().numer_denom_ms(), (100, 3));
    assert_eq!(imported_layers[3]["shape"], "double-arrow");
    assert_eq!(
        imported_layers[3]["shapeSettings"]["arrowCorner"],
        json!({"x":0.75,"y":0.25})
    );
    assert_eq!(workspace["mediaEffectPresets"][0]["title"], "Fixture lens");
    assert_eq!(workspace["communicationDevices"][0]["transport"], "tcp");
    assert_eq!(workspace["communicationDevices"][0]["port"], 4321);
    assert_eq!(workspace["communicationDevices"][1]["transport"], "midi");
    assert!(workspace["communicationDevices"][1].get("midi").is_none());
    let recording = &workspace["recordingPresets"][0];
    assert_eq!(recording["title"], "Fixture split recording");
    assert_eq!(recording["captureDraft"]["container"], "mp4");
    assert_eq!(recording["captureDraft"]["audioMap"], json!([[1]]));
    let group = &workspace["clearGroups"][0];
    assert_eq!(group["layers"], json!([]));
    assert_eq!(group["clearPresentationNext"], true);
    let mut live = json!({"liveSlideId":"current","timelineStartedAtMs":123,
        "presentationNextAnchor":{"slideId":"previous"},
        "announcements":{"slide":{"id":"announcements"}, "player":{"status":"playing"}}});
    orbit_host::clear_groups::apply_group(&mut live, group).unwrap();
    assert_eq!(live["liveSlideId"], "current");
    assert!(live["timelineStartedAtMs"].is_null());
    assert!(live["presentationNextAnchor"].is_null());
    assert_eq!(live["announcements"]["player"]["status"], "paused");
    assert_eq!(live["announcements"]["slide"]["id"], "announcements");
    let warnings = workspace["importWarnings"].as_array().unwrap();
    assert_eq!(
        warnings
            .iter()
            .filter(|warning| warning.as_str().unwrap().contains("text gradient length"))
            .count(),
        1
    );
    assert!(
        !warnings.iter().any(|warning| {
            let warning = warning.as_str().unwrap();
            warning.contains("child build missing")
                || warning.contains("file is not a supported")
                || warning.contains("Reveal")
                || warning.contains("path shape type 0")
                || warning.contains("live video")
        }),
        "{warnings:?}"
    );
    assert_eq!(workspace["stats"]["proPresenterStorage"], "sqlite-v1");
    assert_eq!(std::fs::read(&database).unwrap(), bytes);
    assert!(!sunday.join("Libraries").exists());
    std::fs::write(store.join("workspace-storage-v1"), "unsupported").unwrap();
    assert!(orbit_host::scan_pro_presenter_workspace_at(&sunday)
        .unwrap_err()
        .contains("Unsupported ProPresenter workspace storage version"));

    let set_core_path = |path| {
        let db = rusqlite::Connection::open(rehearsal_store.join("workspace-v1.sqlite3")).unwrap();
        assert_eq!(db.execute("UPDATE workspace_streams SET core_path = ?1 WHERE kind = 'Presentation' AND scope = 0", [path]).unwrap(), 1);
    };
    for (core, expected_id) in [
        (
            "Fixture/Ending in a space ",
            "Fixture/Ending in a space .pro",
        ),
        ("Fixture/Ending in a dot.", "Fixture/Ending in a dot..pro"),
    ] {
        set_core_path(core);
        let scan = app
            .host
            .invoke("scanProPresenterWorkspace", vec![json!(rehearsal)])
            .unwrap();
        let selected = &scan["inventory"]["libraries"][1]["presentations"][0]["id"];
        assert_eq!(selected, expected_id);
        let result = app.host.invoke("selectProPresenterWorkspace", vec![
            scan["path"].clone(),
            json!({"libraries":["Fixture"],"categories":[],"items":{"presentations":[selected]}}),
        ]).unwrap();
        assert_eq!(
            result["workspace"]["library"][0]["title"],
            "Fixture presentation"
        );
    }
    set_core_path("Fixture/..");
    assert!(orbit_host::scan_pro_presenter_workspace_at(&rehearsal)
        .unwrap_err()
        .contains("invalid core path"));
}

fn seed_prop_content_sticker(assets: &std::path::Path) {
    let frames = [
        "UklGRhwAAABXRUJQVlA4TA8AAAAvAUAAEAcQ/Y+CBiKi/wEA",
        "UklGRhwAAABXRUJQVlA4TA8AAAAvAUAAEAfQ/4hCBSKi/wEA",
    ];
    let asset = |index: usize| {
        json!({"id":index.to_string(),"e":1,"u":"","w":2,"h":2,
        "p":format!("data:image/webp;base64,{}", frames[index])})
    };
    let layer = |index: usize, opacity: Value| {
        json!({
            "ty":2,"ddd":0,"bm":0,"ip":0,"op":2,"sr":1,"st":0,"refId":index.to_string(),
        "ks":{"a":{"a":0,"k":[1,1]},"p":{"a":0,"k":[2,2]},"r":{"a":0,"k":0},
            "s":{"a":0,"k":[200,200]},"o":{"a":1,"k":opacity}}
        })
    };
    let animation = json!({"w":4,"h":4,"ip":0,"op":2,"fr":30,"ddd":0,
    "meta":{"g":"ProContent Sticker Studio","renderMode":"image",
        "generator":"ai-image-sequence-compiler@1","loop":"seamless"},
    "assets":[asset(0),asset(1)],
    "layers":[
        layer(1,json!([{"h":1,"s":[0],"t":0},{"h":1,"s":[100],"t":1},{"h":1,"s":[0],"t":2}])),
        layer(0,json!([{"h":1,"s":[100],"t":0},{"h":1,"s":[0],"t":1}]))
    ]});
    std::fs::write(assets.join("sticker.json"), animation.to_string()).unwrap();
}

fn seed_stale_grouped_canvas(app: &Scenario) -> Value {
    // An older machine profile can still have the single-tile canvas after a layout change.
    let settings = app.host.invoke("getSettings", vec![]).unwrap();
    let workspace_path = settings["presenterOrbitWorkspacePath"].clone();
    let initial_canvas = json!({"width":1920,"height":1080});
    let mut machine_screens = settings["screenConfig"].clone();
    let mut layout = orbit_host::output_layout::OutputLayout::from_screen(
        "audience-1",
        &machine_screens["audience-1"],
    )
    .unwrap();
    machine_screens["audience-1"]["outputLayout"] = json!(layout);
    machine_screens["audience-1"]["canvasSize"] = initial_canvas.clone();
    let saved = app
        .host
        .invoke(
            "saveSettings",
            vec![
                json!({"screenConfig":machine_screens}),
                settings["settingsRevision"].clone(),
            ],
        )
        .unwrap();
    layout
        .resize(orbit_host::output_layout::LayoutMode::Grouped, 1, 2, 2)
        .unwrap();
    let snapshot = app
        .host
        .invoke("readWorkspaceSnapshot", vec![workspace_path.clone()])
        .unwrap();
    app.host
        .invoke(
            "mutateScreenConfig",
            vec![
                workspace_path.clone(),
                json!({"type":"update","screenId":"audience-1","patch":{"outputLayout":layout}}),
                saved["settingsRevision"].clone(),
                snapshot["revision"].clone(),
            ],
        )
        .unwrap();
    let settings_file = app
        .host
        .path()
        .app_data_dir()
        .unwrap()
        .join("settings.json");
    let mut stored: Value =
        serde_json::from_slice(&std::fs::read(&settings_file).unwrap()).unwrap();
    assert_eq!(
        stored["screenConfig"]["audience-1"]["canvasSize"],
        json!({"width":3840,"height":1080})
    );
    stored["screenConfig"]["audience-1"]["canvasSize"] = initial_canvas;
    std::fs::write(&settings_file, serde_json::to_vec(&stored).unwrap()).unwrap();
    workspace_path
}

fn assert_imported_text_reveals(slides: &[Value]) {
    use orbit_host::native_compositor::NativeCompositor;
    use orbit_host::native_transitions::{catalog_entry, TextEffect, TransitionKind};

    let expected = [
        (TextEffect::Mask, 2, Some("bottom")),
        (TextEffect::Blur, 4, Some("left")),
        (TextEffect::RandomBlur, 1, None),
        (TextEffect::Fade, 1, Some("right")),
        (TextEffect::ZoomBlur, 8, None),
        (TextEffect::Zoom, 2, None),
    ];
    assert_eq!(slides.len(), expected.len());
    let mut compositor = NativeCompositor::new_static_preview();
    let mut partial_frames = std::collections::HashSet::new();
    for (index, (slide, (effect, grouping, direction))) in slides.iter().zip(expected).enumerate() {
        let transition = &slide["layers"][0]["build"]["transition"];
        let entry = catalog_entry(transition["effectId"].as_str().unwrap()).unwrap();
        assert_eq!(entry.kind, TransitionKind::TextReveal(effect));
        if grouping != 1 {
            assert_eq!(
                transition["variables"]["grouping"].as_f64(),
                Some(f64::from(grouping))
            );
        }
        assert_eq!(transition["direction"].as_str(), direction);
        if effect != TextEffect::Mask {
            assert_eq!(transition["variables"]["motion"].as_f64(), Some(8.0));
            assert_eq!(transition["variables"]["motionStyle"].as_f64(), Some(4.0));
        }
        let build_out = &slide["layers"][0]["buildOut"];
        assert_eq!(build_out["transition"], *transition);
        let build_out_step = build_out["step"].as_u64().unwrap();
        let text = slide["layers"][0]["text"].as_str().unwrap();
        assert!(text.contains("Alpha bravo") && text.contains("Charlie delta"));
        let mut render = |step: u64, elapsed_ms: i64, ignore_builds: bool| {
            let mut slide = slide.clone();
            slide["buildStep"] = json!(step);
            slide["ignoreBuilds"] = json!(ignore_builds);
            let now = chrono::Utc::now().timestamp_millis();
            let mut clock = json!({"0": now - 9000});
            clock[step.to_string()] = json!(now - elapsed_ms);
            let scene = json!({
                "type": "presentation",
                "text": text,
                "presentationThemeSlide": slide,
                "objectBuildEntryKey": format!("imported-reveal-{index}"),
                "objectBuildStepStartedAtMsByStep": clock,
            });
            compositor
                .try_render_layered_for("imported-reveal", &scene, 480, 270)
                .unwrap()
                .flatten()
                .pixels
        };
        let complete = render(0, 9000, false);
        assert!(
            complete == render(0, 9000, true),
            "{effect:?} changed after completion"
        );
        let partial = render(0, 2400, false);
        let outgoing = render(build_out_step, 2400, false);
        let gone = render(build_out_step, 9000, false);
        assert!(complete != gone, "{effect:?} has no visible text");
        assert!(
            partial != complete && partial != gone,
            "{effect:?} has no intermediate Build In"
        );
        assert!(
            outgoing != complete && outgoing != gone,
            "{effect:?} has no intermediate Build Out"
        );
        assert!(partial_frames.insert(partial), "{effect:?}");
    }
}
