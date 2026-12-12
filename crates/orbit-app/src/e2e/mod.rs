//! Operator workflows through the real UI, host, workspace files, and output process on GPUI's test platform.
mod media_drop;
mod output_freeze;
mod stage_import;
mod support;
mod video_outputs;

use gpui::{AppContext, TestAppContext};
use serde_json::{json, Value};
use support::{click, context, Scenario};

#[gpui::test]
fn startup_loads_the_workspace_when_the_local_mcp_port_is_unavailable(cx: &mut TestAppContext) {
    let occupied = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = occupied.local_addr().unwrap();
    let port = address.port();
    let app = Scenario::new(cx, false, |host| {
        let settings = host.invoke("getSettings", vec![]).unwrap();
        let saved = host
            .invoke(
                "saveSettings",
                vec![
                    json!({"remoteSettings": {"mcpEnabled": true, "mcpPort": port}}),
                    settings["settingsRevision"].clone(),
                ],
            )
            .unwrap();
        assert!(saved["localMcpError"]
            .as_str()
            .unwrap()
            .contains(&port.to_string()));
    });
    let settings = app.host.invoke("getSettings", vec![]).unwrap();
    assert!(settings["localMcpError"].is_string());
    assert_eq!(settings["remoteSettings"]["mcpPort"], port);
    let runtime = app.runtime(cx);
    cx.update(|cx| assert!(runtime.output.read(cx).settings["localMcpError"].is_string()));
    drop(occupied);
    let recovered = app.host.invoke("getSettings", vec![]).unwrap();
    assert!(recovered["localMcpError"].is_null());
    assert!(std::net::TcpStream::connect(address).is_ok());
}

fn seed(host: &orbit_host::Host) {
    let settings = host.invoke("getSettings", vec![]).unwrap();
    let path = settings["presenterOrbitWorkspacePath"].clone();
    let loaded = host.invoke("loadWorkspace", vec![path.clone()]).unwrap();
    host.invoke("mutatePresentationLibrary",vec![path,json!({"type":"createPresentation","libraryId":loaded["workspace"]["libraries"][0]["id"],"title":"Sunday service","content":"Opening line\n\nClosing line","splitMode":"paragraph","splitMarker":"","splitUnits":1,"playlistTitle":"Sunday"}),loaded["revision"].clone()]).unwrap();
}

#[gpui::test]
fn file_import_updates_the_library_and_resolves_conflicts_before_continuing(
    cx: &mut TestAppContext,
) {
    let mut app = Scenario::new(cx, false, seed);
    let runtime = app.runtime(cx);
    let original = app.snapshot()["library"][0]["id"].clone();
    let source = support::Folder::new();
    let first = source.0.join("First file.txt");
    let conflict = source.0.join("Sunday service.txt");
    let last = source.0.join("Should not import.txt");
    std::fs::write(&first, "New first slide").unwrap();
    std::fs::write(&conflict, "Replacement slide").unwrap();
    std::fs::write(&last, "Must stay out of the library").unwrap();
    let path = json!(app.workspace.0.join("workspace.sqlite3"));
    let loaded = app
        .host
        .invoke("readWorkspaceSnapshot", vec![path.clone()])
        .unwrap();
    let malformed = app.host.invoke("importPresentationFiles", vec![
        path,
        json!({"sources": ["relative.txt"], "libraryId": loaded["workspace"]["libraries"][0]["id"]}),
        loaded["revision"].clone(),
    ]);
    assert!(malformed.unwrap_err().contains("absolute file paths"));

    let open = |cx: &mut TestAppContext, paths| {
        cx.update(|cx| {
            let import = cx.new(|cx| crate::imports::Imports::new(runtime.clone(), |_| {}, cx));
            import.update(cx, |import, cx| import.open_test_files(paths, cx));
            import
        })
    };
    let import = open(
        cx,
        vec![
            first.clone(),
            conflict.clone(),
            conflict.clone(),
            conflict.clone(),
            conflict.clone(),
            conflict.clone(),
            last.clone(),
        ],
    );
    let handle = cx.update(|cx| import.read(cx).file_window().unwrap());
    assert!(!cx.update(|cx| handle
        .update(cx, |_, window, _| window.is_resizable())
        .unwrap()));
    let mut dialog = gpui::VisualTestContext::from_window(handle, cx);
    click(&mut dialog, "button-playlistId");
    click(&mut dialog, "menu-label-Sunday");
    click(&mut dialog, "button-file-import-confirm");

    let sunday = |app: &Scenario| {
        app.snapshot()["playlist"]
            .as_array()
            .unwrap()
            .iter()
            .find(|playlist| playlist["title"] == "Sunday")
            .unwrap()["items"]
            .clone()
    };
    let conflict_handle =
        |cx: &mut TestAppContext| cx.update(|cx| import.read(cx).file_conflict_window());
    let waiting = |cx: &mut TestAppContext| conflict_handle(cx).is_some();
    let popup = |cx: &mut TestAppContext| {
        gpui::VisualTestContext::from_window(conflict_handle(cx).unwrap(), cx)
    };
    let titles = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            runtime.content.read(cx).workspace["library"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["title"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        })
    };
    app.wait(cx, |app, cx| {
        waiting(cx) && app.visual(cx).debug_bounds("document-1").is_some()
    });
    assert!(titles(cx).contains(&"First file".to_string()));

    cx.update(|cx| {
        let popup = import.read(cx).file_conflict_window().unwrap();
        let width = handle
            .update(cx, |_, window, _| window.viewport_size().width)
            .unwrap();
        popup
            .update(cx, |_, window, _| {
                assert!(!window.is_resizable());
                assert_eq!(window.viewport_size().width, width);
            })
            .unwrap();
    });
    assert!(dialog.debug_bounds("button-file-import-keepBoth").is_none());

    for suffix in 1..=2 {
        click(&mut popup(cx), "button-file-import-keepBoth");
        app.wait(cx, |_, cx| {
            waiting(cx) && titles(cx).contains(&format!("Sunday service-{suffix}"))
        });
    }
    click(&mut popup(cx), "button-file-import-useExisting");
    app.wait(cx, |app, cx| {
        waiting(cx) && sunday(app)[4]["itemId"] == original
    });
    assert_eq!(titles(cx).len(), 4);

    click(&mut popup(cx), "button-file-import-replace");
    app.wait(cx, |app, cx| {
        waiting(cx)
            && app.snapshot()["library"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| {
                    item["id"] == original && item["slides"][0]["content"] == "Replacement slide"
                })
    });
    click(&mut popup(cx), "button-file-conflict-cancel");
    app.wait(cx, |_, cx| {
        cx.update(|cx| import.read(cx).file_window().is_none())
    });
    assert_eq!(titles(cx).len(), 4);
    assert_eq!(sunday(&app).as_array().unwrap().len(), 6);
    let entries = sunday(&app);
    let expected_originals = entries
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["itemId"] == original)
        .count();

    let playlist = app.snapshot()["playlist"]
        .as_array()
        .unwrap()
        .iter()
        .find(|playlist| playlist["title"] == "Sunday")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut visual = app.visual(cx);
    click(&mut visual, &format!("playlist-{playlist}"));
    click(&mut visual, "document-1");
    support::primary_shortcut(&mut visual, "a");
    cx.update(|cx| {
        let ui = runtime.ui.read(cx);
        assert_eq!(ui.selected_documents[0].index, Some(1));
        assert_eq!(ui.selected_documents.len(), 6);
        assert_eq!(
            ui.selected_documents
                .iter()
                .filter(|row| Some(row.item_id.as_str()) == original.as_str())
                .count(),
            expected_originals,
        );
    });
    click(&mut visual, "menu-application");
    cx.update(|cx| {
        let ui = runtime.ui.read(cx);
        assert_eq!(ui.selected_documents.len(), 1);
        assert_eq!(ui.selected_documents[0].index, Some(1));
    });
    visual.simulate_keystrokes("escape");

    let layered = source.0.join("Layered.pro");
    std::fs::write(
        &layered,
        include_bytes!("../../../../tests/fixtures/propresenter/layered.pro"),
    )
    .unwrap();
    let batch = open(
        cx,
        vec![layered.clone(), conflict.clone(), first, layered, last],
    );
    let progress = cx.update(|cx| batch.read(cx).file_window().unwrap());
    click(
        &mut gpui::VisualTestContext::from_window(progress, cx),
        "button-file-import-confirm",
    );
    app.wait(cx, |_, cx| {
        cx.update(|cx| batch.read(cx).file_conflict_window().is_some())
    });
    let revision = |app: &Scenario| {
        app.host
            .invoke(
                "readWorkspaceSnapshot",
                vec![json!(app.workspace.0.join("workspace.sqlite3"))],
            )
            .unwrap()["revision"]
            .as_u64()
            .unwrap()
    };
    let before_commit = revision(&app);
    let choice = cx.update(|cx| batch.read(cx).file_conflict_window().unwrap());
    let mut choice = gpui::VisualTestContext::from_window(choice, cx);
    click(&mut choice, "file-import-apply-all");
    click(&mut choice, "button-file-import-keepBoth");
    app.wait(cx, |_, cx| {
        cx.update(|cx| batch.read(cx).file_window().is_none())
    });
    assert_eq!(revision(&app), before_commit + 1);
    for title in [
        "Sunday service-3",
        "First file-1",
        "Layered song",
        "Layered song-1",
        "Should not import",
    ] {
        assert!(
            titles(cx).iter().any(|imported| imported == title),
            "{title} was not imported"
        );
    }

    let next = open(cx, vec![conflict]);
    let progress = cx.update(|cx| next.read(cx).file_window().unwrap());
    click(
        &mut gpui::VisualTestContext::from_window(progress, cx),
        "button-file-import-confirm",
    );
    app.wait(cx, |_, cx| {
        cx.update(|cx| next.read(cx).file_conflict_window().is_some())
    });
    click(
        &mut gpui::VisualTestContext::from_window(progress, cx),
        "button-file-import-close",
    );
    assert!(cx.update(|cx| next.read(cx).file_conflict_window().is_none()));

    let checkpoint = source.0.join("Completed before cancel.txt");
    std::fs::write(&checkpoint, "Keep this").unwrap();
    let incomplete = source.0.join("Cancelled before starting.txt");
    std::fs::write(&incomplete, "Do not import this").unwrap();
    let result = app.host.import_presentation_files_with_progress(
        &[
            json!(app.workspace.0.join("workspace.sqlite3")),
            json!({"sources": [checkpoint, incomplete], "libraryId": loaded["workspace"]["libraries"][0]["id"]}),
            json!(revision(&app)),
        ],
        |index| index == 0,
    ).unwrap();
    assert_eq!(result["importedFiles"], 1);
    let persisted = app.snapshot();
    let items = persisted["library"].as_array().unwrap();
    assert!(items
        .iter()
        .any(|item| item["title"] == "Completed before cancel"));
    assert!(!items
        .iter()
        .any(|item| item["title"] == "Cancelled before starting"));
}

#[gpui::test]
fn timer_controls_keep_running_while_workspace_writes_are_queued(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, true, |host| {
        let path =
            host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
        let snapshot = host
            .invoke("readWorkspaceSnapshot", vec![path.clone()])
            .unwrap();
        host.invoke(
            "mutateCountdownTimers",
            vec![
                path,
                json!({"type": "create", "baseName": "Service countdown"}),
                snapshot["revision"].clone(),
            ],
        )
        .unwrap();
    });
    let runtime = app.runtime(cx);
    let id = app.snapshot()["countdownTimers"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = cx.update(|cx| runtime.content.read(cx).workspace_path.clone());
    app.wait(cx, |_, cx| {
        cx.update(|cx| runtime.output.read(cx).committed_revision > 0)
    });
    assert!(app
        .host
        .execute_operator_timer(&path, &id, "invalid")
        .unwrap_err()
        .contains("Unsupported timer action"));
    let mut visual = app.visual(cx);
    click(&mut visual, "utility-tabs-2");
    visual.simulate_keystrokes("left");
    assert_eq!(cx.update(|cx| app.main.view.read(cx).utility_tab), "timers");
    visual.simulate_keystrokes("right up down");
    assert_eq!(cx.update(|cx| app.main.view.read(cx).utility_tab), "timers");
    let start = format!("button-start-{id}");
    let release = support::hold_workspace_writes(&app, cx);

    click(&mut visual, &start);
    app.wait(cx, |_, cx| {
        cx.update(|cx| runtime.output.read(cx).live["countdownTimerRuns"][&id]["paused"] == false)
    });
    click(&mut visual, &start);
    app.wait(cx, |_, cx| {
        cx.update(|cx| runtime.output.read(cx).live["countdownTimerRuns"][&id]["paused"] == true)
    });
    release.send(()).unwrap();
}

#[gpui::test]
fn announcement_auto_advance_uses_its_own_transport_and_returns_to_first_slide(
    cx: &mut TestAppContext,
) {
    let mut app = Scenario::new(cx, true, |host| {
        seed(host);
        let path =
            host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
        let snapshot = host
            .invoke("readWorkspaceSnapshot", vec![path.clone()])
            .unwrap();
        host.invoke(
            "mutatePresentationLibrary",
            vec![
                path,
                json!({
                    "type": "mutateItem",
                    "itemId": snapshot["workspace"]["library"][0]["id"],
                    "operation": {"type": "setDestination", "destination": "announcements"},
                }),
                snapshot["revision"].clone(),
            ],
        )
        .unwrap();
    });
    let runtime = app.runtime(cx);
    let mut visual = app.visual(cx);
    click(&mut visual, "document-0");
    app.wait(cx, |app, cx| {
        app.visual(cx).debug_bounds("cue-thumbnail-1").is_some()
            && cx.update(|cx| runtime.output.read(cx).committed_revision > 0)
    });
    click(&mut visual, "button-cue-auto-advance");
    click(&mut visual, "menu-item-5s");
    app.wait(cx, |app, _| {
        app.snapshot()["library"][0]["slides"][1]["completionTargetType"] == "FIRST"
    });
    let slides = app.snapshot()["library"][0]["slides"].clone();
    click(&mut visual, "cue-thumbnail-1");
    assert_eq!(
        cx.update(|cx| runtime.output.read(cx).live["announcements"]["slide"]["id"].clone()),
        slides[1]["id"],
    );
    assert!(visual.debug_bounds("transport-advance").is_none());
    click(&mut visual, "transport-tabs-1");
    assert!(visual.debug_bounds("transport-advance").is_some());
    assert!(visual.debug_bounds("transport-title").is_none());
    assert!(visual.debug_bounds("transport-player-pause").is_none());

    cx.update(|cx| {
        runtime.output.update(cx, |output, _| {
            output.edit_live(|live| live["announcements"]["player"]["elapsedMs"] = json!(5000));
        })
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime.output.read(cx).live["announcements"]["slide"]["id"] == slides[0]["id"]
        })
    });

    click(&mut visual, "transport-advance");
    assert!(
        cx.update(
            |cx| runtime.output.read(cx).live["announcements"]["player"]["intervalSeconds"]
                .is_null()
        )
    );
    assert!(visual.debug_bounds("transport-advance").is_none());
}

#[gpui::test]
fn settings_search_filters_and_opens_matching_sections(cx: &mut TestAppContext) {
    let app = Scenario::new(cx, false, |_| {});
    let settings = app.host.invoke("getSettings", vec![]).unwrap();
    assert_eq!(settings["generalSettings"]["appTheme"], "red");
    cx.update(|cx| {
        assert_eq!(
            orbit_ui::appearance_settings(cx).theme,
            orbit_ui::ThemeSetting::Red
        );
    });
    let runtime = app.runtime(cx);
    let window = cx.add_window(move |window, cx| {
        let view = cx.new(|cx| crate::settings::SettingsView::new(runtime, cx));
        orbit_ui::controls::Root::new(view, window, cx)
    });
    let mut settings = gpui::VisualTestContext::from_window(window.into(), cx);
    settings.run_until_parked();
    let search = settings.debug_bounds("settings-search-input").unwrap();
    let nav = settings.debug_bounds("settings-nav").unwrap();
    assert!(search.origin.y + search.size.height <= nav.origin.y);
    assert!(settings.debug_bounds("settings-nav-devices").is_none());
    assert!(settings
        .debug_bounds("button-general-ccli-layout")
        .is_some());

    let original_size = settings.update(|window, _| window.viewport_size());
    settings.simulate_resize(gpui::size(gpui::px(1120.), gpui::px(320.)));
    settings.run_until_parked();
    let field_y = settings
        .debug_bounds("general-continuous-playlist")
        .unwrap()
        .top();
    let page_scroll = settings
        .debug_bounds("button-settings-page-scroll-down")
        .unwrap();
    let nav_scroll = settings
        .debug_bounds("button-settings-nav-scroll-down")
        .unwrap();
    assert!(page_scroll.left() > nav_scroll.right());
    click(&mut settings, "button-settings-page-scroll-down");
    assert!(
        settings
            .debug_bounds("general-continuous-playlist")
            .unwrap()
            .top()
            < field_y
    );
    click(&mut settings, "button-settings-page-scroll-up");
    settings.simulate_resize(original_size);
    settings.run_until_parked();

    click(&mut settings, "settings-search-input");
    settings.simulate_input("BIT depth");
    settings.run_until_parked();
    assert!(settings
        .debug_bounds("button-general-ccli-layout")
        .is_none());
    click(
        &mut settings,
        "button-settings-result-video/options-settings.general.bitDepth",
    );
    assert!(settings
        .debug_bounds("select-screen-options-bit-depth-trigger")
        .is_some());

    click(&mut settings, "settings-search-input");
    settings.simulate_input("no setting matches this");
    settings.run_until_parked();
    assert!(settings.debug_bounds("settings-search-empty").is_some());
    assert!(settings
        .debug_bounds("button-settings-search-scroll-down")
        .is_none());
    click(&mut settings, "button-settings-search-clear");
    assert!(settings.debug_bounds("settings-search-empty").is_none());
    assert!(settings
        .debug_bounds("select-screen-options-bit-depth-trigger")
        .is_some());
}

#[gpui::test]
fn timecode_settings_save_the_chosen_playlist_without_opening_an_input(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, false, seed);
    let workspace = app
        .host
        .invoke(
            "readWorkspaceSnapshot",
            vec![json!(app.workspace.0.join("workspace.sqlite3"))],
        )
        .unwrap();
    let playlist = workspace["workspace"]["playlist"]
        .as_array()
        .unwrap()
        .iter()
        .find(|playlist| playlist["title"] == "Sunday")
        .unwrap()["id"]
        .clone();
    let runtime = app.runtime(cx);
    let window = cx.add_window(move |window, cx| {
        let view = cx.new(|cx| {
            let mut view = crate::settings::SettingsView::new(runtime, cx);
            view.select("timecode", cx);
            view
        });
        orbit_ui::controls::Root::new(view, window, cx)
    });
    let mut settings = gpui::VisualTestContext::from_window(window.into(), cx);
    settings.run_until_parked();
    app.wait_animated(cx, |_, _| {
        settings
            .debug_bounds("select-timecode-settings-targetPlaylistId-trigger")
            .is_some()
    });
    click(
        &mut settings,
        "select-timecode-settings-targetPlaylistId-trigger",
    );
    click(&mut settings, "select-option-2");
    click(&mut settings, "timecode-offset");
    support::primary_shortcut(&mut settings, "a");
    settings.simulate_input("2.5");
    settings.simulate_keystrokes("enter");
    app.wait(cx, |app, _| {
        let config = app.host.invoke("getTimecodeInputConfig", vec![]).unwrap();
        config["targetPlaylistId"] == playlist
            && config["source"] == "none"
            && config["audioChannel"] == 1
            && config["offsetSeconds"] == 2.5
    });
    let mut config = app.host.invoke("getTimecodeInputConfig", vec![]).unwrap();
    config["source"] = json!("mtc");
    assert!(app
        .host
        .invoke("setTimecodeInputConfig", vec![config])
        .is_err());
    assert_eq!(
        app.host
            .invoke("listenTimecodeInput", vec![json!(true)])
            .unwrap_err(),
        "The LTC monitor does not take any arguments."
    );
    assert_eq!(
        app.host.invoke("listenTimecodeInput", vec![]).unwrap_err(),
        "Choose an audio input device for LTC."
    );
    let devices = app.host.invoke("listTimecodeDevices", vec![]).unwrap();
    assert!(devices["audioInputs"].is_array());
    assert!(devices.get("midiInputs").is_none());
}

#[gpui::test]
fn video_input_sources_share_a_menu_and_keep_the_selected_camera_format(cx: &mut TestAppContext) {
    use orbit_host::camera_devices::{parse_avfoundation_formats, parse_dshow_formats};

    let mut app = Scenario::new(cx, false, |host| {
        assert!(host.invoke("listCameraFormats", vec![]).is_err());
        assert!(host.invoke("listCameraFormats", vec![json!(30)]).is_err());
        assert!(host.invoke("listCameraFormats", vec![json!(" ")]).is_err());
        assert!(host.invoke("previewAudioInput", vec![]).is_err());
        assert_eq!(
            host.invoke("previewAudioInput", vec![Value::Null, json!(false)])
                .unwrap(),
            Value::Null
        );
        assert!(host
            .invoke("previewAudioInput", vec![Value::Null, json!("yes")])
            .is_err());
        assert!(host
            .invoke(
                "previewAudioInput",
                vec![json!({"deviceName":"Fixture"}), json!(false)]
            )
            .is_err());
        let path =
            host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
        let snapshot = host
            .invoke("readWorkspaceSnapshot", vec![path.clone()])
            .unwrap();
        host.invoke("saveWorkspaceContent", vec![
            path,
            json!({"audioInputs":[{"id":"logical-mic","title":"Configured microphone","behaviorMode":"off",
                "videoOnly":false,"linkedVideoInputIds":[],
                "capture":{"deviceName":"USB microphone","channels":[1,1],"levelDb":0,"delayMs":0,"latencyMs":30}
            }]}),
            snapshot["revision"].clone(),
        ]).unwrap();
    });
    let preview = orbit_host::CameraPreview::default();
    let reader = preview.reader(
        orbit_host::camera_devices::CameraMode {
            width: 320,
            height: 180,
            fps: 30.0,
        }
        .source("A stopped preview must never open this camera".into()),
    );
    drop(preview);
    assert_eq!(
        reader.frame_packet().unwrap_err(),
        "The camera preview has stopped."
    );

    let runtime = app.runtime(cx);
    let lanes = runtime.lanes.clone();
    let window = cx.add_window(move |window, cx| {
        let cameras = vec![
            ("USB camera".to_string(), parse_dshow_formats(concat!(
                "[dshow @ ab]   pixel_format=yuyv422  min s=320x180 fps=15 max s=320x180 fps=30\n",
                "[dshow @ ab]   vcodec=mjpeg  min s=800x448 fps=29.97 max s=800x448 fps=29.97\n",
                "[dshow @ ab]   pixel_format=yuyv422  min s=800x448 fps=29.97 max s=800x448 fps=29.97\n",
            ))),
            ("Capture card".to_string(), parse_avfoundation_formats(
                "[avfoundation @ cd] 1920x1080@[24.000000 59.940000]fps",
            )),
        ];
        let mut cameras = cameras;
        let long_list = (16..=80).map(|height| orbit_host::camera_devices::CameraMode {
            width: 160, height, fps: 30.0
        }).collect();
        cameras.push(("Long format list".into(), long_list));
        assert_eq!(cameras[0].1.len(), 3);
        assert_eq!(cameras[1].1.len(), 1);
        let sources = vec![json!({"name":"Studio (OBS)", "urlAddress":"127.0.0.1:5961"})];
        let view = cx.new(|cx| crate::media::VideoInputs::for_settings_with_formats(runtime, cameras, sources, vec![json!({"name":"USB microphone", "channels":1})], cx));
        orbit_ui::controls::Root::new(view, window, cx)
    });
    let mut settings = gpui::VisualTestContext::from_window(window.into(), cx);
    settings.run_until_parked();
    click(&mut settings, "button-video-inputs-list-add");
    assert!(settings.debug_bounds("menu-item-Studio (OBS)").is_some());
    let long_menu = settings
        .debug_bounds("menu-item-Long format list")
        .unwrap()
        .center();
    settings.simulate_mouse_move(long_menu, None, Default::default());
    settings.run_until_parked();
    assert!(settings
        .debug_bounds("button-context-menu-scroll-down")
        .is_some());
    let point = settings
        .debug_bounds("menu-item-USB camera")
        .unwrap()
        .center();
    settings.simulate_mouse_move(point, None, Default::default());
    settings.run_until_parked();
    assert!(settings
        .debug_bounds("menu-item-320 x 180 @ 15 fps")
        .is_none());
    assert!(settings
        .debug_bounds("menu-item-320 x 180 @ 30 fps")
        .is_some());
    assert!(settings
        .debug_bounds("menu-item-1920 x 1080 @ 59.94 fps")
        .is_none());
    assert!(settings
        .debug_bounds("menu-item-1280 x 720 @ 30 fps")
        .is_none());
    let lower_rates = settings
        .debug_bounds("menu-item-320 x 180 @ 30 fps")
        .unwrap()
        .center();
    settings.simulate_mouse_move(lower_rates, None, Default::default());
    settings.run_until_parked();
    assert!(settings
        .debug_bounds("menu-item-320 x 180 @ 15 fps")
        .is_none());
    click(&mut settings, "menu-item-800 x 448 @ 29.97 fps");
    app.wait(cx, |app, _| {
        app.snapshot()["videoInputs"][0]["cameraSource"]
            == json!({
                "deviceName": "USB camera", "width": 800, "height": 448, "fps": 29.97
            })
    });
    assert!(app.snapshot()["videoInputs"][0].get("scale").is_none());
    assert_eq!(app.snapshot()["videoInputs"][0]["title"], "");
    assert!(settings
        .debug_bounds("select-video-input-scale-trigger")
        .is_none());
    assert!(settings
        .debug_bounds("video-input-audio-delay-row")
        .is_some());
    assert!(settings
        .debug_bounds("video-input-audio-volume-row")
        .is_some());
    assert!(settings
        .debug_bounds("video-input-audio-channel-1")
        .is_none());
    let id = app.snapshot()["videoInputs"][0]["id"].clone();
    let (release, queued) = std::sync::mpsc::channel();
    let path = app.workspace.0.join("workspace.sqlite3");
    let _hold_save = lanes.workspace(&path.to_string_lossy(), move |_| {
        queued
            .recv_timeout(std::time::Duration::from_secs(15))
            .map_err(|error| error.to_string())?;
        Ok(json!({}))
    });
    click(&mut settings, "button-video-input-audio-source");
    assert!(settings
        .debug_bounds("menu-item-Configured microphone")
        .is_none());
    assert!(settings.debug_bounds("menu-header-Audio Inputs").is_some());
    assert!(settings.debug_bounds("menu-header-Video Inputs").is_some());
    assert!(settings.debug_bounds("menu-item-Studio (OBS)").is_some());
    click(&mut settings, "menu-item-USB microphone");
    assert!(settings
        .debug_bounds("button-video-input-preview-audio")
        .is_some());
    assert!(settings
        .debug_bounds("button-video-input-channels-monitor")
        .is_some());
    click(&mut settings, "number-stepper-video-input-audio-delay-up");
    click(&mut settings, "video-input-audio-volume");
    support::primary_shortcut(&mut settings, "a");
    settings.simulate_input("-12,5");
    settings.simulate_keystrokes("enter");
    click(&mut settings, "video-input-audio-channel-1");
    click(&mut settings, "button-video-input-audio-source");
    assert!(settings
        .debug_bounds("menu-item-- No audio source -")
        .is_some());
    settings.simulate_keystrokes("escape");
    release.send(()).unwrap();
    app.wait(cx, |app, _| {
        let snapshot = app
            .host
            .invoke(
                "readWorkspaceSnapshot",
                vec![json!(app.workspace.0.join("workspace.sqlite3"))],
            )
            .unwrap();
        let original = &snapshot["effectiveAudioInputs"][0];
        let audio = &snapshot["effectiveAudioInputs"][1];
        original["id"] == "logical-mic"
            && original["capture"]["levelDb"] == 0
            && audio["videoOnly"] == true
            && snapshot["workspace"]["videoInputs"][0]["audioInputId"] == audio["id"]
            && audio["capture"]["deviceName"] == "USB microphone"
            && audio["capture"]["delayMs"] == 1
            && audio["capture"]["levelDb"].as_f64() == Some(-12.5)
            && audio["capture"]["routing"]["routes"][0]["muted"] == true
            && audio["capture"]["routing"]["routes"][1]["muted"] == true
    });
    click(&mut settings, "button-video-input-routing");
    assert!(settings
        .debug_bounds("video-input-routing-matrix")
        .is_some());
    click(&mut settings, "video-input-route-1-1");
    app.wait(cx, |app, _| {
        let snapshot = app
            .host
            .invoke(
                "readWorkspaceSnapshot",
                vec![json!(app.workspace.0.join("workspace.sqlite3"))],
            )
            .unwrap();
        let routes = &snapshot["effectiveAudioInputs"][1]["capture"]["routing"]["routes"];
        routes
            .as_array()
            .is_some_and(|routes| routes.len() == 1 && routes[0]["bus"] == 1)
    });
    click(&mut settings, "button-video-input-routing");
    click(&mut settings, "button-video-input-audio-source");
    click(&mut settings, "menu-item-Studio (OBS)");
    app.wait(cx, |app, _| {
        let snapshot = app
            .host
            .invoke(
                "readWorkspaceSnapshot",
                vec![json!(app.workspace.0.join("workspace.sqlite3"))],
            )
            .unwrap();
        snapshot["effectiveAudioInputs"]
            .as_array()
            .is_some_and(|inputs| inputs.len() == 2)
            && snapshot["effectiveAudioInputs"][1]["capture"]["ndiSource"]["name"] == "Studio (OBS)"
    });
    click(&mut settings, "button-video-input-audio-source");
    click(&mut settings, "menu-item-- No audio source -");
    app.wait(cx, |app, _| {
        let snapshot = app.snapshot();
        snapshot["videoInputs"][0]["audioInputId"].is_null()
            && snapshot["audioInputs"]
                .as_array()
                .is_some_and(|inputs| inputs.len() == 1)
            && snapshot["audioInputs"][0]["id"] == "logical-mic"
    });
    click(&mut settings, "button-video-input-source");
    click(&mut settings, "menu-item-Studio (OBS)");
    app.wait(cx, |app, _| {
        let input = &app.snapshot()["videoInputs"][0];
        input["id"] == id
            && input.get("cameraSource").is_none()
            && input["ndiSource"] == json!({"name":"Studio (OBS)", "urlAddress":"127.0.0.1:5961"})
    });
    click(&mut settings, "button-video-input-source");
    click(&mut settings, "menu-item-No video source");
    app.wait(cx, |app, _| {
        let input = &app.snapshot()["videoInputs"][0];
        input["id"] == id && input.get("ndiSource").is_none()
    });
}

#[gpui::test]
fn select_all_shortcut_leaves_cues_and_unrelated_controls_alone(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, false, seed);
    let mut visual = app.visual(cx);
    click(&mut visual, "document-0");
    app.wait(cx, |app, cx| {
        app.visual(cx).debug_bounds("cue-thumbnail-1").is_some()
    });
    click(&mut visual, "cue-thumbnail-0");
    support::primary_shortcut(&mut visual, "a");
    assert!(visual.debug_bounds("cue-selection-1").is_none());

    let shell_focus = cx.update(|cx| app.main.view.read(cx).focus.clone());
    click(&mut visual, "utility-tabs-1");
    visual.update(|window, _| assert!(!shell_focus.is_focused(window)));
    support::primary_shortcut(&mut visual, "a");
    visual.update(|window, _| assert!(shell_focus.is_focused(window)));
    assert!(visual.debug_bounds("cue-selection-1").is_none());

    visual.simulate_keystrokes("tab");
    let tab_focus = visual.update(|window, cx| window.focused(cx).unwrap());
    assert_ne!(tab_focus, shell_focus);
    support::primary_shortcut(&mut visual, "a");
    visual.update(|window, _| assert!(tab_focus.is_focused(window)));
}

#[gpui::test]
fn empty_space_in_prop_and_macro_grids_dismisses_selection(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, false, |host| {
        let path =
            host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
        let loaded = host.invoke("loadWorkspace", vec![path.clone()]).unwrap();
        let mut workspace = loaded["workspace"].clone();
        for title in ["First prop", "Second prop"] {
            workspace = orbit_host::plan_props_mutation(
                &workspace,
                &json!({"type":"create","baseTitle":title}),
            )
            .unwrap()
            .workspace;
        }
        host.invoke(
            "saveWorkspaceContent",
            vec![path, json!({
                "props": workspace["props"],
                "macros": [
                    {"id":"first-macro","name":"First macro","actions":[],"collectionIds":["test-macros"]},
                    {"id":"second-macro","name":"Second macro","actions":[],"collectionIds":["test-macros"]},
                ],
                "macroCollections": [{"id":"test-macros","title":"Test macros"}],
            }), loaded["revision"].clone()],
        )
        .unwrap();
    });
    let props = app.snapshot()["props"].clone();
    let prop_id = |title| {
        props
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["title"] == title)
            .unwrap()["id"]
            .as_str()
            .unwrap()
    };
    let mut visual = app.visual(cx);
    let runtime = app.runtime(cx);
    for (tab, grid, first, second, key, deleted, kept) in [
        (
            "utility-tabs-4",
            "props-rows",
            format!("prop-row-{}", prop_id("First prop")),
            format!("prop-row-{}", prop_id("Second prop")),
            "props",
            prop_id("First prop"),
            prop_id("Second prop"),
        ),
        (
            "utility-tabs-5",
            "macro-rows",
            "macro-entry-first-macro".into(),
            "macro-entry-second-macro".into(),
            "macros",
            "first-macro",
            "second-macro",
        ),
    ] {
        click(&mut visual, tab);
        let grid = visual.debug_bounds(grid).unwrap();
        let second_bounds = visual
            .debug_bounds(Box::leak(second.into_boxed_str()))
            .unwrap();
        assert!(grid.right() > second_bounds.right());
        let empty = gpui::point(
            (grid.right() + second_bounds.right()) / 2.,
            second_bounds.center().y,
        );
        visual.simulate_click(empty, Default::default());
        support::primary_shortcut(&mut visual, "a");
        visual.simulate_click(empty, Default::default());
        visual.run_until_parked();
        context(&mut visual, &first);
        if key == "macros" {
            assert!(visual.debug_bounds("menu-item-Edit").is_none());
        }
        click(&mut visual, "menu-item-Delete");
        assert!(cx.update(|cx| runtime.content.read(cx).workspace[key]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["id"] == kept)));
        app.wait(cx, |app, _| {
            app.snapshot()[key]
                .as_array()
                .unwrap()
                .iter()
                .all(|entry| entry["id"] != deleted)
        });
    }
    click(&mut visual, "button-macro-create");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    app.wait(cx, |app, _| {
        app.snapshot()["macros"].as_array().unwrap().len() == 2
    });
    let macros = app.snapshot()["macros"].clone();
    assert!(macros[0].get("color").is_none());
    let color = macros[1]["color"].as_str().unwrap();
    assert!(orbit_ui::controls::parse_hex_input(color).is_some());
    let new_id = macros[1]["id"].as_str().unwrap();
    let icon: &'static str = Box::leak(format!("macro-icon-{new_id}").into_boxed_str());
    let mut resize = |width: f32| {
        let handle = visual.debug_bounds("divider-RightWidth").unwrap().center();
        let delta = visual.debug_bounds("region-right").unwrap().size.width - gpui::px(width);
        let to = gpui::point(handle.x + delta, handle.y);
        visual.simulate_mouse_down(handle, gpui::MouseButton::Left, Default::default());
        visual.simulate_mouse_move(to, Some(gpui::MouseButton::Left), Default::default());
        visual.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
        visual.run_until_parked();
        let first = visual.debug_bounds("macro-icon-second-macro").unwrap();
        let second = visual.debug_bounds(icon).unwrap();
        assert_eq!(first.size, second.size);
        second.left() - first.right()
    };
    let narrow = resize(340.);
    let wider = resize(360.);
    assert!(wider > narrow);
    assert!(resize(390.) < wider);
    context(&mut visual, &format!("macro-entry-{new_id}"));
    click(&mut visual, "menu-item-Copy");
    let empty = visual.debug_bounds("macro-rows").unwrap().center();
    visual.simulate_mouse_down(empty, gpui::MouseButton::Right, Default::default());
    visual.simulate_mouse_up(empty, gpui::MouseButton::Right, Default::default());
    visual.run_until_parked();
    for label in [
        "Rename",
        "Change color",
        "Change icon",
        "Run on workspace startup",
        "Cut",
        "Copy",
        "Paste",
        "Duplicate",
        "Delete",
    ] {
        let selector = Box::leak(format!("menu-item-{label}").into_boxed_str());
        assert!(visual.debug_bounds(selector).is_some(), "{label}");
    }
    click(&mut visual, "menu-item-Paste");
    app.wait(cx, |app, _| {
        let snapshot = app.snapshot();
        snapshot["macros"][2]["color"] == color && snapshot["macros"][2]["id"] != new_id
    });
    for count in 4..=6 {
        click(&mut visual, "button-macro-create");
        visual.simulate_keystrokes("enter");
        visual.run_until_parked();
        app.wait(cx, |app, _| {
            app.snapshot()["macros"].as_array().unwrap().len() == count
        });
    }
    let snapshot = app.snapshot();
    let last = snapshot["macros"][5]["id"].as_str().unwrap();
    let last: &'static str = Box::leak(format!("macro-entry-{last}").into_boxed_str());
    let below = visual.debug_bounds(last).unwrap();
    let entry: &'static str = Box::leak(format!("macro-entry-{new_id}").into_boxed_str());
    let before = visual.debug_bounds(entry).unwrap();
    assert!(below.top() >= before.bottom());
    context(&mut visual, entry);
    click(&mut visual, "menu-item-Rename");
    assert!(visual.debug_bounds("macro-inline-name").is_some());
    assert!(visual.debug_bounds(icon).unwrap().top() > before.top());
    assert_eq!(visual.debug_bounds(entry), Some(before));
    assert_eq!(visual.debug_bounds(last), Some(below));
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert_eq!(visual.debug_bounds(last), Some(below));

    let left = visual.debug_bounds("macro-entry-second-macro").unwrap();
    let gap = gpui::point((left.right() + before.left()) / 2., before.center().y);
    visual.simulate_mouse_down(below.center(), gpui::MouseButton::Left, Default::default());
    for _ in 0..2 {
        visual.simulate_mouse_move(gap, Some(gpui::MouseButton::Left), Default::default());
        visual.run_until_parked();
    }
    let marker = visual.debug_bounds("macro-drop-line").unwrap();
    assert!(f32::from(marker.center().x - gap.x).abs() <= 1.);
    visual.simulate_mouse_up(gap, gpui::MouseButton::Left, Default::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("macro-drop-line").is_none());
    app.wait(cx, |app, _| {
        let updated = app.snapshot();
        let order = &updated["macroCollections"][0]["macroOrder"];
        order[0] == "second-macro" && order[1] == snapshot["macros"][5]["id"] && order[2] == new_id
    });
}

#[gpui::test]
fn media_playlist_selection_deletes_only_selected_playlists_and_folders(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, false, |host| {
        let path =
            host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
        let snapshot = host
            .invoke("readWorkspaceSnapshot", vec![path.clone()])
            .unwrap();
        host.invoke(
            "saveWorkspaceContent",
            vec![path, json!({"mediaLibraries":[
                {"id":"first","title":"First","type":"playlist","mediaType":"graphics"},
                {"id":"middle","title":"Middle","type":"playlist","mediaType":"graphics"},
                {"id":"last","title":"Last","type":"playlist","mediaType":"graphics"},
                {"id":"audio-folder","title":"Audio folder","type":"folder","mediaType":"audio","collapsed":true},
                {"id":"audio-child","title":"Nested playlist","type":"playlist","mediaType":"audio","parentId":"audio-folder"},
                {"id":"audio-remove","title":"Remove audio","type":"playlist","mediaType":"audio"},
                {"id":"audio-keep","title":"Keep audio","type":"playlist","mediaType":"audio"}
            ]}), snapshot["revision"].clone()],
        )
        .unwrap();
    });
    let mut visual = app.visual(cx);
    let contains = |app: &Scenario, id| {
        app.snapshot()["mediaLibraries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["id"] == id)
    };
    let modified_click = |visual: &mut gpui::VisualTestContext, selector, keys| {
        let point = visual.debug_bounds(selector).unwrap().center();
        visual.simulate_click(point, keys);
        visual.run_until_parked();
    };
    let toggle = gpui::Modifiers {
        control: !cfg!(target_os = "macos"),
        platform: cfg!(target_os = "macos"),
        ..Default::default()
    };
    click(&mut visual, "media-library-row-first");
    modified_click(
        &mut visual,
        "media-library-row-last",
        gpui::Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    modified_click(&mut visual, "media-library-row-middle", toggle);
    context(&mut visual, "media-library-row-last");
    let release_media = support::hold_workspace_writes(&app, cx);
    click(&mut visual, "menu-item-Delete");
    assert!(visual.debug_bounds("media-library-row-first").is_none());
    assert!(visual.debug_bounds("media-library-row-last").is_none());
    assert!(contains(&app, "first"));

    let release_audio = support::hold_workspace_writes(&app, cx);
    click(&mut visual, "utility-tabs-0");
    click(&mut visual, "media-library-label-audio-folder");
    support::primary_shortcut(&mut visual, "a");
    modified_click(&mut visual, "media-library-row-audio-keep", toggle);
    context(&mut visual, "media-library-row-audio-remove");
    click(&mut visual, "menu-item-Delete");
    assert!(visual
        .debug_bounds("media-library-row-audio-remove")
        .is_none());
    release_media.send(()).unwrap();
    let runtime = app.runtime(cx);
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime.content.read(cx).workspace["mediaLibraries"]
                .as_array()
                .is_some_and(|rows| {
                    rows.iter()
                        .all(|row| row["id"] != "first" && row["id"] != "last")
                })
        })
    });
    assert!(contains(&app, "middle"));
    assert!(contains(&app, "audio-remove"));
    assert!(visual
        .debug_bounds("media-library-row-audio-remove")
        .is_none());
    release_audio.send(()).unwrap();
    app.wait(cx, |app, _| {
        !contains(app, "audio-folder") && !contains(app, "audio-remove")
    });
    assert!(!contains(&app, "audio-child"));
    assert!(contains(&app, "audio-keep"));
}

#[gpui::test]
fn media_bin_can_add_one_video_input_twice_with_independent_scaling(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, true, |host| {
        use base64::Engine as _;
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(16, 9)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let thumbnail = base64::engine::general_purpose::STANDARD.encode(png.into_inner());
        let path =
            host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
        let snapshot = host
            .invoke("readWorkspaceSnapshot", vec![path.clone()])
            .unwrap();
        let source = json!({"id":"studio", "title":"Studio camera", "thumbnailPng":thumbnail, "audioInputId":"studio-mic",
            "cameraSource":{"deviceName":"Orbit E2E placeholder camera", "width":320,"height":180,"fps":30}});
        let mut malformed = source.clone();
        malformed["mediaItems"] = json!([{"id":"invalid","scale":"zoom","order":1}]);
        assert!(host
            .invoke(
                "saveWorkspaceContent",
                vec![
                    path.clone(),
                    json!({"videoInputs":[malformed]}),
                    snapshot["revision"].clone()
                ]
            )
            .is_err());
        host.invoke(
            "saveWorkspaceContent",
            vec![
                path,
                json!({
                    "videoInputs":[source, {"id":"spare","title":""}],
                    "mediaEffectPresets":[{"id":"studio-tint","title":"Studio tint","effects":{
                        "mediaHue":20,"mediaSaturation":1,"mediaBrightness":0,"mediaContrast":1
                    }}],
                    "audioInputs":[{"id":"studio-mic","title":"Studio microphone","behaviorMode":"off","linkedVideoInputIds":[],"capture":{
                        "deviceName":"Orbit E2E missing microphone","channels":[1,2],"levelDb":0,"delayMs":0,"latencyMs":30
                    }}]
                }),
                snapshot["revision"].clone(),
            ],
        )
        .unwrap();
    });
    let runtime = app.runtime(cx);
    let media_runtime = runtime.clone();
    let window = cx.add_window(move |window, cx| {
        let view = cx.new(|cx| crate::media::MediaBin::new(media_runtime, cx));
        orbit_ui::controls::Root::new(view, window, cx)
    });
    let mut media = gpui::VisualTestContext::from_window(window.into(), cx);
    media.run_until_parked();
    click(&mut media, "media-library-video-inputs");
    assert!(media.debug_bounds("button-video-input-media-add").is_some());
    media.simulate_keystrokes("up");
    assert!(media.debug_bounds("button-video-input-media-add").is_none());
    media.simulate_keystrokes("down");
    for count in 1..=2 {
        click(&mut media, "button-video-input-media-add");
        assert!(media
            .debug_bounds("menu-item-Video input settings")
            .is_some());
        click(&mut media, "menu-item-Studio camera");
        app.wait(cx, |app, _| {
            app.snapshot()["videoInputs"][0]["mediaItems"]
                .as_array()
                .is_some_and(|items| items.len() == count)
        });
    }

    let inputs = app.snapshot()["videoInputs"].clone();
    let items = inputs[0]["mediaItems"].as_array().unwrap();
    let first = items[0]["id"].as_str().unwrap();
    let second = items[1]["id"].as_str().unwrap();
    assert_ne!(first, second);
    let first_tile = format!("video-input-media-{first}");
    let second_tile = format!("video-input-media-{second}");
    context(&mut media, &first_tile);
    click(&mut media, "menu-item-Scaling");
    click(&mut media, "menu-item-Scale to Fill");
    app.wait(cx, |app, _| {
        let snapshot = app.snapshot();
        let source = &snapshot["videoInputs"][0];
        source.get("scale").is_none()
            && source["mediaItems"][0]["scale"] == "fill"
            && source["mediaItems"][1]["scale"] == "fit"
    });
    let from = media
        .debug_bounds(Box::leak(first_tile.clone().into_boxed_str()))
        .unwrap()
        .center();
    let target = media
        .debug_bounds(Box::leak(second_tile.clone().into_boxed_str()))
        .unwrap();
    let to = target.center();
    media.simulate_mouse_down(from, gpui::MouseButton::Left, Default::default());
    media.simulate_mouse_move(to, Some(gpui::MouseButton::Left), Default::default());
    media.run_until_parked();
    media.simulate_mouse_move(to, Some(gpui::MouseButton::Left), Default::default());
    media.run_until_parked();
    assert!(media.debug_bounds("video-input-drag-thumbnail").is_some());
    let insertion = media.debug_bounds("video-input-drop-line").unwrap();
    assert!(insertion.left() < target.right() && insertion.right() > target.right());
    assert!(insertion.size.height > insertion.size.width);
    media.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
    media.run_until_parked();
    app.wait(cx, |app, _| {
        let items = &app.snapshot()["videoInputs"][0]["mediaItems"];
        items[0]["order"] == 2 && items[1]["order"] == 1
    });

    context(&mut media, &second_tile);
    click(&mut media, "menu-item-Behaviour");
    click(&mut media, "menu-item-Foreground");
    context(&mut media, &second_tile);
    click(&mut media, "menu-item-Scaling");
    click(&mut media, "menu-item-Scale + Blur");
    context(&mut media, &second_tile);
    click(&mut media, "menu-item-Inspector...");
    for selector in [
        "media-inspector-tabs-0",
        "media-inspector-tabs-1",
        "media-inspector-tabs-2",
        "media-inspector-preview",
        "inspector-audio-meters",
        "button-video-inspector-source",
    ] {
        assert!(media.debug_bounds(selector).is_some(), "{selector}");
    }
    let meters = media.debug_bounds("inspector-audio-meters").unwrap();
    assert!(meters.size.width < gpui::px(30.));
    assert!(media.debug_bounds("media-inspector-tabs-3").is_none());
    click(&mut media, "inspector-action-name");
    support::primary_shortcut(&mut media, "a");
    media.simulate_input("Studio close-up");
    media.simulate_keystrokes("enter");
    app.wait(cx, |app, _| {
        app.snapshot()["videoInputs"][0]["mediaItems"][1]["title"] == "Studio close-up"
    });
    click(&mut media, "media-inspector-tabs-1");
    click(&mut media, "select-mediaAlignment-trigger");
    click(&mut media, "select-option-2");
    click(&mut media, "delaySeconds");
    support::primary_shortcut(&mut media, "a");
    media.simulate_input("2.5");
    media.simulate_keystrokes("enter");
    app.wait(cx, |app, _| {
        let snapshot = app.snapshot();
        let item = &snapshot["videoInputs"][0]["mediaItems"][1];
        item["mediaAlignment"] == "Top Right" && item["delaySeconds"] == 2.5
    });
    click(&mut media, "media-inspector-tabs-2");
    click(&mut media, "button-media-preset");
    click(&mut media, "menu-item-Studio tint");
    app.wait(cx, |app, _| {
        let snapshot = app.snapshot();
        let item = &snapshot["videoInputs"][0]["mediaItems"][1];
        item["mediaEffectPresetId"] == "studio-tint" && item["mediaHue"] == 20
    });
    click(&mut media, "button-effect-add");
    click(&mut media, "menu-item-Blur");
    app.wait(cx, |app, _| {
        let snapshot = app.snapshot();
        let item = &snapshot["videoInputs"][0]["mediaItems"][1];
        item["behavior"] == "foreground" && item["mediaEffects"][0]["enabled"] == true
    });
    media.simulate_keystrokes("escape");
    media.run_until_parked();
    assert!(media.debug_bounds("media-inspector-tabs-0").is_none());

    let screen = cx.update(|cx| {
        crate::output::view::screens(runtime.output.read(cx).snapshot.as_ref().unwrap())[0]
            .0
            .clone()
    });
    for (tile, item, scale) in [
        (first_tile, first, "Scale to Fill"),
        (second_tile, second, "Scale + Blur"),
    ] {
        support::click_animated(&mut media, Box::leak(tile.into_boxed_str()));
        let started_at = cx.update(|cx| {
            let live = &runtime.output.read(cx).live;
            assert_eq!(live["liveVideoInputId"], "studio");
            assert_eq!(live["liveVideoInputMediaId"], item);
            live["liveVideoInputStartedAtMs"].as_u64().unwrap()
        });
        app.wait_animated(cx, |app, _| {
            crate::state::runtime::output_call(&app.host, "getOutputContent", vec![json!(screen)])
                .is_ok_and(|scene| {
                    let slide = &scene["videoInputSlide"];
                    slide["layers"][0]["mediaScale"] == scale
                        && (item != second
                            || (slide["videoInputBehavior"] == "foreground"
                                && slide["videoInputVisibleAtMs"] == started_at + 2500
                                && slide["layers"][0]["mediaAlignment"] == "Top Right"
                                && slide["layers"][0]["mediaHue"] == 20
                                && slide["layers"][0]["mediaEffects"][0]["enabled"] == true))
                })
        });
    }
    let mut operator = app.visual(cx);
    support::click_animated(&mut operator, "cue-clear-all");
    app.wait_animated(cx, |app, _| {
        crate::state::runtime::output_call(&app.host, "getOutputContent", vec![json!(screen)])
            .is_ok_and(|scene| scene["videoInputSlide"].is_null())
    });
    click(&mut media, "button-video-input-media-add");
    click(&mut media, "menu-item-Input 2");
    app.wait(cx, |app, _| {
        app.snapshot()["videoInputs"][1]["mediaItems"][0]["id"].is_string()
    });
    let placeholder = app.snapshot()["videoInputs"][1]["mediaItems"][0]["id"].clone();
    let placeholder = placeholder.as_str().unwrap();
    let tile = format!("video-input-media-{placeholder}");
    let indicator = Box::leak(format!("video-input-placeholder-{placeholder}").into_boxed_str());
    assert!(media.debug_bounds(indicator).is_some());
    click(&mut media, &tile);
    cx.update(|cx| assert!(runtime.output.read(cx).live["liveVideoInputId"].is_null()));
    context(&mut media, &tile);
    click(&mut media, "menu-item-Inspector...");
    click(&mut media, "button-video-inspector-source");
    assert!(media.debug_bounds("menu-item-Input 2").is_some());
    assert!(media
        .debug_bounds("menu-item-Video input settings")
        .is_some());
    click(&mut media, "menu-item-Studio camera");
    app.wait(cx, |app, _| {
        let snapshot = app.snapshot();
        snapshot["videoInputs"][0]["mediaItems"][2]["id"] == placeholder
            && snapshot["videoInputs"][1]["mediaItems"][0].is_null()
    });
}

#[gpui::test]
fn input_settings_reorder_and_delete_without_changing_the_other_input(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, false, |host| {
        let settings = host.invoke("getSettings", vec![]).unwrap();
        let path = settings["presenterOrbitWorkspacePath"].clone();
        let loaded = host.invoke("loadWorkspace", vec![path.clone()]).unwrap();
        let invalid = host.invoke(
            "saveWorkspaceContent",
            vec![
                path.clone(),
                json!({"videoInputs":[{"id":"invalid","title":"Invalid","thumbnailPng":true}]}),
                loaded["revision"].clone(),
            ],
        );
        assert!(invalid.unwrap_err().contains("thumbnail"));
        host.invoke(
            "saveWorkspaceContent",
            vec![
                path,
                json!({
                    "videoInputs":[{"id":"v1","title":"Camera"},{"id":"v2","title":"Laptop"},
                        {"id":"v3","title":"Guest"},{"id":"v4","title":"Wide"},{"id":"v5","title":"Spare"}],
                    "audioInputs":[{"id":"a1","title":"Mic"},
                        {"id":"a2","title":"Mixer","behaviorMode":"auto-on","linkedVideoInputIds":[],
                         "capture":{"deviceName":"Orbit E2E missing microphone","channels":[1,2],"levelDb":0,"delayMs":0,"latencyMs":30}},
                        {"id":"private-audio","title":"Video microphone","videoOnly":true}],
                }),
                loaded["revision"].clone(),
            ],
        )
        .unwrap();
    });
    let runtime = app.runtime(cx);
    let window = cx.add_window(move |window, cx| {
        let view = cx.new(|cx| {
            let mut view = crate::settings::SettingsView::new(runtime, cx);
            view.select("inputs", cx);
            view
        });
        orbit_ui::controls::Root::new(view, window, cx)
    });
    let mut settings = gpui::VisualTestContext::from_window(window.into(), cx);
    settings.run_until_parked();

    click(&mut settings, "input-audio-transition");
    app.wait(cx, |app, _| {
        let settings = app.host.invoke("getSettings", vec![]).unwrap();
        settings["generalSettings"]["inputAudioTransitionMs"]
            .as_u64()
            .unwrap()
            > 0
    });

    let height = settings
        .debug_bounds("video-inputs-list-items")
        .unwrap()
        .size
        .height;
    let row_height = settings
        .debug_bounds("video-inputs-list-item-v1")
        .unwrap()
        .size
        .height;
    assert_eq!(height, row_height * 4.);
    click(&mut settings, "button-video-inputs-list-down");
    click(&mut settings, "button-video-inputs-list-up");

    for (field, list, first_id, second_id, title, remaining) in [
        (
            "videoInputs",
            "video-inputs-list",
            "v1",
            "v2",
            "Operator laptop",
            4,
        ),
        (
            "audioInputs",
            "audio-inputs-list",
            "a1",
            "a2",
            "Main mixer",
            1,
        ),
    ] {
        if field == "audioInputs" {
            click(&mut settings, "inputs-type-1");
            assert!(settings
                .debug_bounds("audio-inputs-list-item-private-audio")
                .is_none());
            assert_eq!(
                height,
                settings
                    .debug_bounds("audio-inputs-list-items")
                    .unwrap()
                    .size
                    .height
            );
            assert!(settings
                .debug_bounds("button-audio-inputs-list-down")
                .is_none());
        }
        let first = Box::leak(format!("{list}-item-{first_id}").into_boxed_str());
        let second = Box::leak(format!("{list}-item-{second_id}").into_boxed_str());
        let from = settings.debug_bounds(first).unwrap().center();
        let to = settings.debug_bounds(second).unwrap().center();
        settings.simulate_mouse_down(from, gpui::MouseButton::Left, Default::default());
        settings.simulate_mouse_move(to, Some(gpui::MouseButton::Left), Default::default());
        settings.run_until_parked();
        settings.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
        settings.run_until_parked();
        app.wait(cx, |app, _| app.snapshot()[field][0]["id"] == second_id);
        let name_selector = Box::leak(format!("{list}-title-{second_id}").into_boxed_str());
        let name = settings.debug_bounds(name_selector).unwrap().center();
        settings.simulate_mouse_move(name, None, Default::default());
        settings.simulate_event(gpui::MouseDownEvent {
            position: name,
            button: gpui::MouseButton::Left,
            click_count: 2,
            first_mouse: false,
            modifiers: Default::default(),
        });
        settings.simulate_event(gpui::MouseUpEvent {
            position: name,
            button: gpui::MouseButton::Left,
            click_count: 2,
            modifiers: Default::default(),
        });
        settings.run_until_parked();
        let rename = Box::leak(format!("{list}-rename").into_boxed_str());
        assert!(settings.debug_bounds(rename).is_some());
        settings.simulate_input(title);
        let list_bounds = settings
            .debug_bounds(Box::leak(format!("{list}-items").into_boxed_str()))
            .unwrap();
        let outside = gpui::point(list_bounds.center().x, list_bounds.bottom() + gpui::px(10.));
        settings.simulate_mouse_move(outside, None, Default::default());
        settings.simulate_click(outside, Default::default());
        settings.run_until_parked();
        assert!(settings.debug_bounds(rename).is_none());
        app.wait(cx, |app, _| app.snapshot()[field][0]["title"] == title);
        context(&mut settings, first);
        click(&mut settings, "menu-item-Delete");
        app.wait(cx, |app, _| {
            let snapshot = app.snapshot();
            let inputs: Vec<_> = snapshot[field]
                .as_array()
                .unwrap()
                .iter()
                .filter(|input| input["videoOnly"] != true)
                .collect();
            inputs.len() == remaining && inputs[0]["id"] == second_id && inputs[0]["title"] == title
        });
        assert!(settings.debug_bounds(second).is_some());
    }
    click(&mut settings, "button-audio-input-links");
    assert!(settings.debug_bounds("audio-input-links-list").is_some());
    click(&mut settings, "button-audio-input-links");
    assert!(settings
        .debug_bounds("button-audio-input-channels-monitor")
        .is_some());
    assert!(settings
        .debug_bounds("audio-input-audio-channel-2")
        .is_some());
    let source = settings.debug_bounds("button-audio-input-source").unwrap();
    settings.simulate_click(
        gpui::point(source.right() - gpui::px(8.), source.center().y),
        Default::default(),
    );
    settings.run_until_parked();
    let option = settings
        .debug_bounds("menu-item-- No audio source -")
        .unwrap();
    assert!((option.left() - source.left()).abs() <= gpui::px(2.));
    assert!((option.size.width - source.size.width).abs() <= gpui::px(2.));
    settings.simulate_keystrokes("escape");
    click(&mut settings, "audio-input-volume");
    support::primary_shortcut(&mut settings, "a");
    settings.simulate_input("-9");
    settings.simulate_keystrokes("enter");
    app.wait(cx, |app, _| {
        let snapshot = app
            .host
            .invoke(
                "readWorkspaceSnapshot",
                vec![json!(app.workspace.0.join("workspace.sqlite3"))],
            )
            .unwrap();
        snapshot["effectiveAudioInputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|input| input["id"] == "a2" && input["capture"]["levelDb"].as_f64() == Some(-9.))
    });
    click(&mut settings, "button-audio-inputs-list-add");
    click(&mut settings, "menu-item-- No audio source -");
    app.wait(cx, |app, _| {
        app.snapshot()["audioInputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|input| {
                input["videoOnly"] == false
                    && input["behaviorMode"] == "off"
                    && input["title"] == ""
            })
    });
    assert!(settings.debug_bounds("button-audio-input-links").is_none());
}

#[gpui::test]
fn saved_device_action_reports_retirement(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, false, |host| {
        let settings = host.invoke("getSettings", vec![]).unwrap();
        let path = settings["presenterOrbitWorkspacePath"].clone();
        let loaded = host.invoke("loadWorkspace", vec![path.clone()]).unwrap();
        let patch = json!({"macros":[{"id":"device-macro","name":"Device macro","actions":[
            {"id":"device-action","type":"communication","enabled":true}
        ]}]});
        host.invoke(
            "saveWorkspaceContent",
            vec![path, patch, loaded["revision"].clone()],
        )
        .unwrap();
    });
    let runtime = app.runtime(cx);
    cx.update(|cx| {
        crate::automation::run(
            &runtime,
            vec![json!({"id":"run-macro","type":"macro","targetId":"device-macro"})],
            0,
            cx,
        );
    });
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            let message = cx
                .global::<orbit_ui::Translator>()
                .t("automation.macros.communicationRetired");
            runtime.output.read(cx).error.as_deref() == Some(message.as_str())
        })
    });
}

#[gpui::test]
fn sqlite_workspace_copy_keeps_media_and_a_failed_save_keeps_committed_content(
    cx: &mut TestAppContext,
) {
    let app = Scenario::new(cx, false, seed);
    let source = support::Folder::new();
    let image = source.0.join("asset.png");
    image::RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255]))
        .save(&image)
        .unwrap();
    let path = app.workspace.0.join("workspace.sqlite3");
    let read = || {
        app.host
            .invoke("readWorkspaceSnapshot", vec![json!(path)])
            .unwrap()
    };
    let original = read();
    let asset =
        json!({"id":"portable-image","type":"image","title":"Portable image","sourcePath":image});
    app.host
        .invoke(
            "saveWorkspaceContent",
            vec![
                json!(path),
                json!({"media":[asset]}),
                original["revision"].clone(),
            ],
        )
        .unwrap();
    let saved = read();
    assert_eq!(saved["workspace"]["media"][0]["id"], "portable-image");
    let missing = json!({
        "id":"missing-image",
        "type":"image",
        "title":"Missing image",
        "sourcePath":source.0.join("missing.png"),
    });
    assert!(app
        .host
        .invoke(
            "saveWorkspaceContent",
            vec![
                json!(path),
                json!({"media":[missing]}),
                saved["revision"].clone()
            ],
        )
        .is_err());
    assert_eq!(read(), saved);

    let mut invalid_library = saved["workspace"]["library"].clone();
    invalid_library[0]["backgroundMediaPath"] = json!("orbit-workspace-path:Media/../invalid.png");
    let error = app
        .host
        .invoke(
            "saveWorkspaceContent",
            vec![
                json!(path),
                json!({"library":invalid_library}),
                saved["revision"].clone(),
            ],
        )
        .unwrap_err();
    assert!(error.contains("Reserved managed media reference"));
    assert_eq!(read(), saved);

    let catalog = app
        .host
        .invoke(
            "duplicateOrbitWorkspace",
            vec![json!(path), json!("Duplicate")],
        )
        .unwrap();
    let duplicate = catalog["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "Duplicate")
        .unwrap();
    let duplicate_path = std::path::Path::new(duplicate["path"].as_str().unwrap());
    let moved = support::Folder::new();
    let relocated = moved.0.join("relocated");
    std::fs::rename(duplicate_path.parent().unwrap(), &relocated).unwrap();
    let opened = app
        .host
        .invoke("loadWorkspace", vec![json!(relocated)])
        .unwrap();
    assert_ne!(opened["workspace"]["id"], saved["workspace"]["id"]);
    assert_eq!(
        opened["workspace"]["library"],
        saved["workspace"]["library"]
    );
    let media = &opened["workspace"]["media"][0];
    let managed = std::path::Path::new(media["sourcePath"].as_str().unwrap());
    assert_eq!(media["id"], "portable-image");
    assert!(managed.starts_with(relocated.canonicalize().unwrap().join("Media/Assets")));
    assert_eq!(
        std::fs::read(managed).unwrap(),
        std::fs::read(&image).unwrap()
    );

    let repository = support::Folder::new();
    let sync = |path: Value, direction| {
        let request = json!({
            "repository":repository.0, "direction":direction, "replace":true,
            "scopes":["libraries","playlists","media","themes"],
        });
        let plan = app
            .host
            .invoke("previewWorkspaceSync", vec![path.clone(), request.clone()])
            .unwrap();
        app.host
            .invoke(
                "applyWorkspaceSync",
                vec![path, request, plan["token"].clone()],
            )
            .unwrap()
    };
    sync(opened["workspace"]["workspacePath"].clone(), "upload");
    let other = app
        .host
        .invoke("createOrbitWorkspace", vec![json!("Synced show")])
        .unwrap();
    let synced = sync(other["workspace"]["workspacePath"].clone(), "download");
    assert_eq!(
        synced["workspace"]["library"],
        saved["workspace"]["library"]
    );
    assert_eq!(synced["workspace"]["media"][0]["id"], "portable-image");
    let synced_asset = synced["workspace"]["media"][0]["sourcePath"]
        .as_str()
        .unwrap();
    assert_eq!(
        std::fs::read(synced_asset).unwrap(),
        std::fs::read(&image).unwrap()
    );
}

#[gpui::test]
fn toolbar_applies_formatting_to_the_active_presentation_and_themes_to_selected_playlists(
    cx: &mut TestAppContext,
) {
    let mut app = Scenario::new(cx, false, |host| {
        seed(host);
        let path =
            host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
        let loaded = host.invoke("loadWorkspace", vec![path.clone()]).unwrap();
        let library = host
            .invoke(
                "mutatePresentationLibrary",
                vec![
                    path.clone(),
                    json!({"type":"create","baseTitle":"Second library"}),
                    loaded["revision"].clone(),
                ],
            )
            .unwrap();
        host.invoke(
            "mutatePresentationLibrary",
            vec![
                path,
                json!({"type":"createPresentation","libraryId":library["createdLibraryId"],
                "title":"Second service","content":"Another line","splitMode":"paragraph",
                "splitMarker":"","splitUnits":1,"playlistTitle":"Wednesday"}),
                library["revision"].clone(),
            ],
        )
        .unwrap();
    });
    let mut visual = app.visual(cx);
    let runtime = app.runtime(cx);
    let thumbnail = |app: &Scenario, cx: &mut TestAppContext| {
        cx.update(|cx| {
            app.main
                .view
                .read(cx)
                .cue_thumbnails
                .read(cx)
                .presented_thumbnail(0, cx)
        })
    };
    cx.update(|cx| {
        let mark = app
            .main
            .view
            .read(cx)
            .logo
            .to_image_data(cx.svg_renderer())
            .unwrap();
        let pixels = mark.as_bytes(0).unwrap();
        assert_eq!(&pixels[..3], &[0, 0, 0]);
        assert!(pixels[3] > 0);
        assert!(pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[3] == 255));
    });
    let commands = cx.update(|cx| app.main.view.read(cx).commands.clone());
    visual.update(|window, cx| assert!(commands.run("view-grid", false, window, cx)));
    let libraries = app.snapshot()["libraries"].clone();
    let first_library = libraries[0]["id"].as_str().unwrap();
    let second_library = libraries[1]["id"].as_str().unwrap();
    click(&mut visual, &format!("library-{first_library}"));
    visual.simulate_keystrokes("down");
    assert!(cx.update(|cx| runtime.ui.read(cx).selected_library_id == second_library));
    visual.simulate_keystrokes("up");
    assert!(cx.update(|cx| runtime.ui.read(cx).selected_library_id == first_library));
    support::primary_shortcut(&mut visual, "a");
    assert_eq!(
        cx.update(|cx| runtime.ui.read(cx).selected_library_ids.clone()),
        [first_library.to_owned(), second_library.to_owned()],
    );
    click(&mut visual, "document-0");
    assert!(cx.update(|cx| runtime.ui.read(cx).selected_library_ids.is_empty()));
    app.wait(cx, |app, cx| thumbnail(app, cx).is_some());
    click(&mut visual, "menu-application");
    assert!(visual.debug_bounds("menu-item-Check for updates").is_some());
    visual.simulate_keystrokes("escape");
    click(&mut visual, "cue-thumbnail-0");
    let before = app.snapshot();
    click(&mut visual, "tool-text");
    assert!(visual.debug_bounds("toolbar-text-panel").is_some());
    assert!(visual.debug_bounds("button-toolbar-text-apply").is_none());
    assert_eq!(app.snapshot()["library"], before["library"]);
    let centered = thumbnail(&app, cx).unwrap();
    let release = support::hold_workspace_writes(&app, cx);
    let alignment = visual
        .debug_bounds("toolbar-text-textHorizontalAlign")
        .unwrap();
    visual.simulate_click(
        gpui::point(
            alignment.left() + alignment.size.width / 8.,
            alignment.center().y,
        ),
        Default::default(),
    );
    app.wait(cx, |app, cx| {
        thumbnail(app, cx).is_some_and(|frame| frame != centered)
    });
    assert_eq!(app.snapshot()["library"], before["library"]);
    assert!(cx.update(|cx| {
        let content = runtime.content.read(cx);
        let presentation = content
            .items
            .get(before["library"][0]["id"].as_str().unwrap())
            .unwrap();
        presentation.value["slides"]
            .as_array()
            .unwrap()
            .iter()
            .all(|slide| slide["textStyle"]["textHorizontalAlign"] == "left")
    }));
    release.send(()).unwrap();
    click(&mut visual, "toolbar-text-fontSize");
    visual.simulate_input("111");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(250));
    app.wait(cx, |app, _| {
        app.snapshot()["library"][0]["slides"]
            .as_array()
            .unwrap()
            .iter()
            .all(|slide| slide["textStyle"]["fontSize"] == 111)
    });
    let dial = visual
        .debug_bounds("toolbar-text-shadow-angle-dial")
        .unwrap();
    visual.simulate_click(
        dial.center() + gpui::point(gpui::px(6.), gpui::px(0.)),
        Default::default(),
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(250));
    app.wait(cx, |app, _| {
        app.snapshot()["library"][0]["slides"]
            .as_array()
            .unwrap()
            .iter()
            .all(|slide| slide["textStyle"]["shadowAngle"] == 90)
    });
    let snapshot = app.snapshot();
    assert_eq!(snapshot["library"][1], before["library"][1]);
    assert_eq!(
        snapshot["library"][0]["slides"][0]["content"],
        "Opening line"
    );

    click(&mut visual, "tool-text");
    let playlist_selector = |title| {
        let playlist = snapshot["playlist"]
            .as_array()
            .unwrap()
            .iter()
            .find(|playlist| playlist["title"] == title)
            .unwrap();
        format!("playlist-{}", playlist["id"].as_str().unwrap())
    };
    click(&mut visual, &playlist_selector("Sunday"));
    visual.simulate_keystrokes("down");
    assert_eq!(
        cx.update(|cx| format!("playlist-{}", runtime.ui.read(cx).selected_playlist_id)),
        playlist_selector("Wednesday"),
    );
    visual.simulate_keystrokes("up");
    support::primary_shortcut(&mut visual, "a");
    assert_eq!(
        cx.update(|cx| runtime.ui.read(cx).selected_playlist_ids.len()),
        snapshot["playlist"].as_array().unwrap().len()
    );
    click(&mut visual, &playlist_selector("Sunday"));
    let wednesday = Box::leak(playlist_selector("Wednesday").into_boxed_str());
    let row = visual.debug_bounds(wednesday).unwrap().center();
    visual.simulate_click(
        row,
        gpui::Modifiers {
            control: !cfg!(target_os = "macos"),
            platform: cfg!(target_os = "macos"),
            ..Default::default()
        },
    );
    visual.run_until_parked();
    click(&mut visual, "tool-theme");
    assert!(cx.update(|cx| runtime.ui.read(cx).selected_playlist_ids.is_empty()));
    let first_theme = (0..5)
        .map(|index| format!("theme-picker-all-{index}"))
        .filter(|id| {
            visual
                .debug_bounds(Box::leak(id.clone().into_boxed_str()))
                .is_some()
        })
        .nth(1)
        .expect("A second theme is available");
    click(&mut visual, &first_theme);
    click(&mut visual, "theme-picker-slide-0");
    let original_theme = &snapshot["library"][0]["slides"][0]["presentationThemeId"];
    app.wait(cx, |app, _| {
        app.snapshot()["library"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|item| item["slides"].as_array().unwrap())
            .all(|slide| {
                slide["presentationThemeId"].is_string()
                    && &slide["presentationThemeId"] != original_theme
            })
    });
}

#[gpui::test]
fn library_authoring_saves_and_reopens_the_workspace(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, false, seed);
    let mut visual = app.visual(cx);
    context(&mut visual, "document-0");
    click(&mut visual, "menu-item-Rename");
    visual.simulate_input("Opening worship");
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| {
        app.snapshot()["library"][0]["title"] == "Opening worship"
    });
    context(&mut visual, "document-0");
    click(&mut visual, "menu-item-Duplicate");
    app.wait(cx, |app, cx| {
        app.snapshot()["library"].as_array().unwrap().len() == 2
            && app.visual(cx).debug_bounds("document-1").is_some()
    });
    let saved = app.snapshot();
    assert_eq!(saved["library"][0]["slides"].as_array().unwrap().len(), 2);
    assert_eq!(
        saved["playlist"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["title"] == "Sunday")
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    click(&mut visual, "document-1");
    let runtime = app.runtime(cx);
    let selected = cx.update(|cx| runtime.ui.read(cx).selected_library_item_id.clone());
    app.restart(cx);
    assert_eq!(app.snapshot()["library"], saved["library"]);
    let runtime = app.runtime(cx);
    assert_eq!(
        cx.update(|cx| runtime.ui.read(cx).selected_library_item_id.clone()),
        selected
    );
    assert!(cx.update(|cx| runtime
        .content
        .read(cx)
        .items
        .iter()
        .any(|item| item.title == "Opening worship")));
    assert!(app.visual(cx).debug_bounds("document-1").is_some());
    let commands = cx.update(|cx| app.main.view.read(cx).commands.clone());
    let mut visual = app.visual(cx);
    click(&mut visual, "document-0");
    support::primary_shortcut(&mut visual, "a");
    assert_eq!(
        cx.update(|cx| runtime.ui.read(cx).selected_documents.len()),
        2
    );
    app.wait(cx, |app, cx| {
        app.visual(cx).debug_bounds("cue-thumbnail-0").is_some()
    });
    click(&mut visual, "cue-thumbnail-0");
    let first = visual.debug_bounds("cue-thumbnail-0").unwrap().center();
    let next = visual.debug_bounds("cue-thumbnail-1").unwrap();
    let after = gpui::point(next.right() - gpui::px(3.), next.bottom() - gpui::px(3.));
    visual.simulate_mouse_down(first, gpui::MouseButton::Left, Default::default());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    visual.run_until_parked();
    assert!(visual.debug_bounds("cue-reorder-marker").is_none());
    visual.simulate_mouse_move(after, Some(gpui::MouseButton::Left), Default::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("cue-reorder-marker").is_some());
    visual.simulate_mouse_move(first, Some(gpui::MouseButton::Left), Default::default());
    visual.simulate_mouse_up(first, gpui::MouseButton::Left, Default::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("cue-reorder-marker").is_none());
    let item_id = cx.update(|cx| runtime.ui.read(cx).selected_library_item_id.clone());
    let original = app.snapshot()["library"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == item_id)
        .unwrap()["slides"]
        .clone();
    let release = support::hold_workspace_writes(&app, cx);
    for index in 2..4 {
        click(&mut visual, "button-cue-new-slide");
        let tile = Box::leak(format!("cue-thumbnail-{index}").into_boxed_str());
        app.wait(cx, |app, cx| app.visual(cx).debug_bounds(tile).is_some());
    }
    let preview = cx
        .update(|cx| runtime.content.read(cx).items.get(&item_id).unwrap().value["slides"].clone());
    assert_eq!(preview[2]["content"], "");
    assert_eq!(preview[3]["content"], "");
    assert_ne!(preview[2]["id"], preview[3]["id"]);
    assert_eq!(
        preview[3]["presentationThemeId"],
        original[1]["presentationThemeId"]
    );
    assert_eq!(
        app.snapshot()["library"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == item_id)
            .unwrap()["slides"],
        original
    );
    release.send(()).unwrap();
    app.wait(cx, |app, _| {
        app.snapshot()["library"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| {
                item["id"] == item_id
                    && item["slides"][2]["id"] == preview[2]["id"]
                    && item["slides"][3]["id"] == preview[3]["id"]
            })
    });
    click(&mut visual, "cue-thumbnail-0");
    visual.update(|window, cx| assert!(commands.run("open-slide-canvas", false, window, cx)));
    visual.run_until_parked();
    assert!(visual.debug_bounds("slide-notes-panel").is_some());
    click(&mut visual, "button-toggle-slide-notes");
    assert!(visual.debug_bounds("slide-notes-panel").is_none());
    click(&mut visual, "button-toggle-slide-notes");
    assert!(visual.debug_bounds("notes-inspector").is_some());
    assert!(visual.debug_bounds("button-object-format-bold").is_some());
    assert!(visual.debug_bounds("button-show").is_some());
    let slide_name = visual
        .debug_bounds("authoring-slide-name-0")
        .unwrap()
        .center();
    visual.simulate_event(gpui::MouseDownEvent {
        position: slide_name,
        button: gpui::MouseButton::Left,
        click_count: 2,
        first_mouse: false,
        modifiers: Default::default(),
    });
    visual.simulate_event(gpui::MouseUpEvent {
        position: slide_name,
        button: gpui::MouseButton::Left,
        click_count: 2,
        modifiers: Default::default(),
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("canvas-slide-rename").is_some());
    visual.simulate_input("Opening title");
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| {
        app.snapshot()["library"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| {
                item["id"] == item_id
                    && item["slides"][0]["name"] == "Opening title"
                    && item["slides"][0]["content"] == original[0]["content"]
            })
    });
    assert!(visual.debug_bounds("canvas-slide-rename").is_none());
    click(&mut visual, "button-show");
    app.wait(cx, |_, cx| {
        cx.update(|cx| runtime.output.read(cx).live["liveSlide"]["name"] == "Opening title")
    });
    let viewport = visual.debug_bounds("canvas-viewport").unwrap();
    let notes_bounds = visual.debug_bounds("notes-content").unwrap();
    click(&mut visual, "button-notes-ruler");
    assert!(visual.debug_bounds("notes-measure").is_none());
    assert_eq!(visual.debug_bounds("canvas-viewport").unwrap(), viewport);
    let expanded = visual.debug_bounds("notes-content").unwrap();
    assert!(expanded.top() < notes_bounds.top());
    assert_eq!(expanded.bottom(), notes_bounds.bottom());
    for id in ["notes-stop-0", "notes-stop-1", "notes-stop-2"] {
        assert!(visual.debug_bounds(id).is_some());
    }
    click(&mut visual, "button-notes-ruler");
    assert_eq!(visual.debug_bounds("canvas-viewport").unwrap(), viewport);
    assert_eq!(visual.debug_bounds("notes-content").unwrap(), notes_bounds);
    let start = visual.debug_bounds("notes-stop-2").unwrap().center();
    let end = gpui::point(start.x - gpui::px(80.), start.y);
    visual.simulate_mouse_down(start, gpui::MouseButton::Left, Default::default());
    visual.simulate_mouse_move(end, Some(gpui::MouseButton::Left), Default::default());
    visual.simulate_mouse_up(end, gpui::MouseButton::Left, Default::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("notes-stop-2").unwrap().center().x < start.x);
    app.wait(cx, |app, cx| {
        app.visual(cx).debug_bounds("notes-rendered-text").is_some()
    });
    click(&mut visual, "notes-content");
    visual.simulate_input("Speaker note");
    visual.run_until_parked();
    assert_ne!(
        cx.update(|cx| runtime.output.read(cx).live["liveSlide"]["notes"].clone()),
        "Speaker note"
    );
    click(&mut visual, "slide-live-edit");
    app.wait(cx, |_, cx| {
        cx.update(|cx| runtime.output.read(cx).live["liveSlide"]["notes"] == "Speaker note")
    });
    click(&mut visual, "button-object-format-bold");
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime.output.read(cx).live["liveSlide"]["notesRuns"][0]["style"]["bold"] == true
        })
    });
    click(&mut visual, "slide-live-edit");
    click(&mut visual, "button-object-format-bold");
    app.wait(cx, |app, _| {
        app.snapshot()["library"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| {
                item["id"] == item_id && item["slides"][0]["notesRuns"][0]["style"]["bold"] == false
            })
    });
    assert!(cx.update(
        |cx| runtime.output.read(cx).live["liveSlide"]["notesRuns"][0]["style"]["bold"] == true
    ));
    click(&mut visual, "notes-content");
    visual.simulate_keystrokes("end");
    visual.simulate_input("\nSecond line");
    visual.run_until_parked();
    click(&mut visual, "button-object-format-italic");
    app.wait(cx, |app, _| {
        app.snapshot()["library"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| {
                let slide = &item["slides"][0];
                item["id"] == item_id
                    && slide["notes"] == "Speaker note\nSecond line"
                    && slide["notesRuns"].as_array().is_some_and(|runs| {
                        runs.iter()
                            .any(|r| r["text"] == "Second line" && r["style"]["italic"] == true)
                            && runs[0]["style"]["italic"] != true
                    })
            })
    });
    click(&mut visual, "notes-content");
    visual.simulate_keystrokes("ctrl-end shift-left shift-left shift-left shift-left");
    visual.run_until_parked();
    assert!(visual
        .debug_bounds("canvas-object-text-selection")
        .is_some());
    click(&mut visual, "button-object-format-underline");
    app.wait(cx, |app, _| {
        app.snapshot()["library"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| {
                let slide = &item["slides"][0];
                item["id"] == item_id
                    && slide["notesRuns"].as_array().is_some_and(|runs| {
                        if runs.iter().any(|r| r["style"]["underline"] == true) {
                            assert!(
                            runs.iter()
                                .any(|r| r["text"] == "line" && r["style"]["underline"] == true),
                            "{runs:?}"
                        );
                            true
                        } else {
                            false
                        }
                    })
            })
    });
    click(&mut visual, "notes-content");
    visual.simulate_keystrokes("ctrl-end");
    visual.run_until_parked();
    let triangle = visual.debug_bounds("notes-stop-0").unwrap().center();
    let first = visual.debug_bounds("notes-stop-1").unwrap().center();
    assert!(first.x > triangle.x);
    let moved = gpui::point(first.x + gpui::px(55.), first.y);
    visual.simulate_mouse_down(first, gpui::MouseButton::Left, Default::default());
    visual.simulate_mouse_move(moved, Some(gpui::MouseButton::Left), Default::default());
    visual.simulate_mouse_up(moved, gpui::MouseButton::Left, Default::default());
    visual.run_until_parked();
    assert_eq!(
        visual.debug_bounds("notes-stop-1").unwrap().center().x,
        moved.x
    );
    assert_eq!(
        visual.debug_bounds("notes-stop-0").unwrap().center().x,
        triangle.x
    );
    click(&mut visual, "notes-content");
    visual.simulate_keystrokes("ctrl-home");
    visual.run_until_parked();
    assert_eq!(
        visual.debug_bounds("notes-stop-1").unwrap().center().x,
        first.x
    );
    visual.simulate_keystrokes("ctrl-end");
    visual.run_until_parked();
    assert_eq!(
        visual.debug_bounds("notes-stop-1").unwrap().center().x,
        moved.x
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(750));
    app.wait(cx, |app, _| {
        app.snapshot()["library"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| {
                let slide = &item["slides"][0];
                let rulers = &slide["notesTextStyle"]["editorRuler"];
                item["id"] == item_id
                    && slide["notes"] == "Speaker note\nSecond line"
                    && rulers[0]["first"].is_null()
                    && rulers[1]["first"].is_number()
                    && rulers[0]["right"].is_number()
            })
    });
    let path = cx.update(|cx| runtime.content.read(cx).workspace_path.clone());
    let revision = app
        .host
        .invoke("readWorkspaceSnapshot", vec![json!(path)])
        .unwrap()["revision"]
        .clone();
    assert!(app
        .host
        .invoke(
            "mutatePresentationLibrary",
            vec![
                json!(path),
                json!({"type":"mutateItem","itemId":item_id,
                "operation":{"type":"setSlideName","slideId":original[0]["id"],"name":" "}}),
                revision,
            ],
        )
        .unwrap_err()
        .contains("Slide name is required."));
    let saved = app.snapshot()["library"].clone();
    app.restart(cx);
    assert_eq!(app.snapshot()["library"], saved);
}

#[gpui::test]
fn deleted_playlist_stays_hidden_after_an_earlier_save(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, false, seed);
    let runtime = app.runtime(cx);
    let workspace = app.snapshot();
    let index = workspace["playlist"]
        .as_array()
        .unwrap()
        .iter()
        .position(|entry| entry["title"] == "Sunday")
        .unwrap();
    let playlist = workspace["playlist"][index]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let row = Box::leak(format!("playlist-{playlist}").into_boxed_str());
    let mut visual = app.visual(cx);
    click(&mut visual, row);
    context(&mut visual, "document-0");
    let release_entry = support::hold_workspace_writes(&app, cx);
    click(&mut visual, "menu-item-Delete");
    assert!(visual.debug_bounds("document-0").is_none());
    assert_eq!(
        app.snapshot()["playlist"][index]["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let release_playlist = support::hold_workspace_writes(&app, cx);
    context(&mut visual, row);
    click(&mut visual, "menu-item-Delete");
    assert!(visual.debug_bounds(row).is_none());
    release_entry.send(()).unwrap();
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime.content.read(cx).workspace["playlist"][index]["items"]
                .as_array()
                .is_some_and(Vec::is_empty)
        })
    });
    assert_eq!(app.snapshot()["playlist"][index]["id"], playlist);
    assert!(visual.debug_bounds(row).is_none());
    release_playlist.send(()).unwrap();
    app.wait(cx, |app, _| {
        app.snapshot()["playlist"]
            .as_array()
            .is_some_and(|entries| entries.iter().all(|entry| entry["id"] != playlist))
    });
}

#[gpui::test]
fn slide_arrows_refresh_the_program_preview_after_it_has_been_idle(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, true, seed);
    let runtime = app.runtime(cx);
    let preview = cx.update(|cx| {
        app.main
            .view
            .read(cx)
            .output_preview
            .read(cx)
            .program_preview()
            .clone()
    });
    let shown = |app: &Scenario, cx: &mut TestAppContext| {
        app.visual(cx)
            .update(|window, cx| window.simulate_next_frame(cx));
        cx.update(|cx| preview.read(cx).presented_visual())
    };
    let mut visual = app.visual(cx);
    click(&mut visual, "document-0");
    app.wait(cx, |app, cx| {
        cx.update(|cx| runtime.output.read(cx).committed_revision > 0)
            && app.visual(cx).debug_bounds("cue-thumbnail-1").is_some()
            && shown(app, cx).is_some()
    });
    let blank = shown(&app, cx).unwrap();
    click(&mut visual, "cue-thumbnail-0");
    app.wait(cx, |app, cx| {
        shown(app, cx).is_some_and(|frame| frame != blank)
    });
    let opening = shown(&app, cx).unwrap();
    for (key, text, frame_change) in [
        ("right", "Closing line", true),
        ("left", "Opening line", false),
    ] {
        app.wait(cx, |_, cx| {
            cx.update(|cx| !preview.read(cx).frame.read(cx).is_visible())
        });
        visual.simulate_keystrokes(key);
        app.wait(cx, |_, cx| {
            cx.update(|cx| runtime.output.read(cx).live["liveSlide"]["content"] == text)
        });
        app.wait(cx, |app, cx| {
            shown(app, cx).is_some_and(|frame| frame != blank && (frame != opening) == frame_change)
        });
    }
}

#[gpui::test]
fn presentation_take_next_and_clear_reach_a_real_output_process(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, true, |host| {
        seed(host);
        let path =
            host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
        let snapshot = host
            .invoke("readWorkspaceSnapshot", vec![path.clone()])
            .unwrap();
        let mut invalid_template = snapshot["workspace"]["ccliTemplate"].clone();
        assert_eq!(invalid_template["layers"].as_array().unwrap().len(), 1);
        invalid_template["layers"][0]["textStyle"]["linkedTextEnabled"] = json!(false);
        assert!(host
            .invoke(
                "saveWorkspaceContent",
                vec![
                    path.clone(),
                    json!({"ccliTemplate": invalid_template}),
                    snapshot["revision"].clone()
                ]
            )
            .unwrap_err()
            .contains("must remain linked"));
        let legacy = host
            .invoke(
                "saveWorkspaceContent",
                vec![
                    path.clone(),
                    json!({"scheduledEvents":[{"id":"retired-calendar-event"}]}),
                    snapshot["revision"].clone(),
                ],
            )
            .unwrap();
        host.invoke("mutatePresentationLibrary", vec![path, json!({
            "type": "mutateItem", "itemId": snapshot["workspace"]["library"][0]["id"],
            "operation": {"type": "setPresentationSetting", "field": "title", "value": "Sunday worship"}
        }), legacy["revision"].clone()]).unwrap();
    });
    assert_eq!(
        app.snapshot()["scheduledEvents"][0]["id"],
        "retired-calendar-event"
    );
    let runtime = app.runtime(cx);
    app.wait(cx, |app, cx| {
        app.host
            .state::<crate::output_process::OutputRoute>()
            .0
            .get()
            .unwrap()
            .attached()
            && cx.update(|cx| {
                let output = runtime.output.read(cx);
                output.snapshot.is_some() && output.committed_revision > 0
            })
    });
    let screen = cx.update(|cx| {
        crate::output::view::screens(runtime.output.read(cx).snapshot.as_ref().unwrap())[0]
            .0
            .clone()
    });
    let output = |app: &Scenario| -> Value {
        crate::state::runtime::output_call(&app.host, "getOutputContent", vec![json!(screen)])
            .unwrap()
    };
    let mut visual = app.visual(cx);
    let commands = cx.update(|cx| app.main.view.read(cx).commands.clone());
    let settings_runtime = runtime.clone();
    let settings_window = cx.add_window(move |window, cx| {
        let view = cx.new(|cx| crate::settings::SettingsView::new(settings_runtime, cx));
        orbit_ui::controls::Root::new(view, window, cx)
    });
    let mut settings = gpui::VisualTestContext::from_window(settings_window.into(), cx);
    settings.run_until_parked();
    click(&mut settings, "button-general-ccli-layout");
    visual.run_until_parked();
    assert!(visual.debug_bounds("ccli-objects").is_some());
    assert!(visual.debug_bounds("authoring-layout-scroll").is_none());
    for tool in [
        "theme-text-tool",
        "theme-shape-tool",
        "theme-pen",
        "theme-new-image",
        "theme-new-video-input",
        "theme-new-web",
    ] {
        assert!(visual
            .debug_bounds(Box::leak(format!("button-{tool}").into_boxed_str()))
            .is_some());
    }
    assert!(visual.debug_bounds("button-theme-new-ndi").is_none());
    click(&mut visual, "button-theme-object-0-hide");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(750));
    app.wait(cx, |app, _| {
        app.snapshot()["ccliTemplate"]["layers"][0]["hidden"] == true
    });
    click(&mut visual, "button-theme-object-0-hide");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(750));
    app.wait(cx, |app, _| {
        app.snapshot()["ccliTemplate"]["layers"][0]["hidden"] == false
    });
    click(&mut visual, "canvas-object-0");
    visual.simulate_keystrokes("delete");
    assert!(visual.debug_bounds("canvas-object-0").is_some());
    click(&mut visual, "button-theme-shape-tool");
    click(&mut visual, "canvas-shape-rectangle");
    visual.update(|window, cx| assert!(commands.run("close-canvas", false, window, cx)));
    app.wait(cx, |app, _| {
        app.snapshot()["ccliTemplate"]["layers"]
            .as_array()
            .is_some_and(|layers| layers.len() == 2)
    });
    let saved_template = app.snapshot()["ccliTemplate"].clone();
    assert_eq!(
        saved_template["layers"][0]["textStyle"]["linkedTextSource"],
        "CCLI"
    );
    click(&mut visual, "document-0");
    app.wait(cx, |app, cx| {
        app.visual(cx).debug_bounds("cue-thumbnail-1").is_some()
    });
    click(&mut visual, "cue-thumbnail-0");
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| {
        let scene = output(app);
        scene["text"] == "Opening line"
            && scene["ccliSlide"] == saved_template
            && scene["linkedTextContext"]["ccli"]["title"] == "Sunday worship"
    });
    let item = app.snapshot()["library"][0].clone();
    let edit_lines = |cx: &mut TestAppContext, opening: &str, closing: &str| {
        cx.update(|cx| {
            crate::cues::actions::mutate(
                &runtime,
                item["id"].as_str().unwrap(),
                json!({"type":"setSlideContents", "changes":[
                    {"slideId":item["slides"][0]["id"],"content":opening},
                    {"slideId":item["slides"][1]["id"],"content":closing}
                ]}),
                cx,
            );
        });
    };
    edit_lines(cx, "Edited opening", "Edited closing");
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            let content = runtime.content.read(cx);
            content
                .items
                .get(item["id"].as_str().unwrap())
                .unwrap()
                .value["slides"][0]["content"]
                == "Edited opening"
        })
    });
    assert_eq!(output(&app)["text"], "Opening line");
    assert_eq!(
        cx.update(
            |cx| runtime.output.read(cx).snapshot.as_ref().unwrap()["liveSlide"]["content"].clone()
        ),
        "Opening line"
    );
    click(&mut visual, "cue-thumbnail-0");
    app.wait(cx, |app, _| output(app)["text"] == "Edited opening");
    visual.simulate_keystrokes("right");
    app.wait(cx, |app, _| output(app)["text"] == "Edited closing");
    edit_lines(cx, "Opening line", "Closing line");
    app.wait(cx, |app, _| {
        app.snapshot()["library"][0]["slides"][0]["content"] == "Opening line"
    });
    visual.simulate_keystrokes("left");
    app.wait(cx, |app, _| output(app)["text"] == "Opening line");
    let mut scene = output(&app);
    scene["ccliSlide"]["layers"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    let frame = orbit_host::native_compositor::render_scene_still(&scene, 320, 180).unwrap();
    let mut without_ccli = scene;
    without_ccli.as_object_mut().unwrap().remove("ccliSlide");
    let without_ccli =
        orbit_host::native_compositor::render_scene_still(&without_ccli, 320, 180).unwrap();
    assert_ne!(frame.pixels, without_ccli.pixels);
    visual.simulate_keystrokes("right");
    app.wait(cx, |app, _| {
        let scene = output(app);
        scene["text"] == "Closing line" && scene["ccliSlide"].is_null()
    });
    click(&mut settings, "general-ccli-license");
    settings.simulate_input("001234");
    settings.simulate_keystrokes("enter");
    click(&mut settings, "select-general-ccli-placement-trigger");
    click(&mut settings, "select-option-1");
    app.wait(cx, |app, _| {
        let scene = output(app);
        scene["ccliSlide"] == saved_template
            && scene["linkedTextContext"]["ccliLicenseNumber"] == "001234"
            && app.host.invoke("getSettings", vec![]).unwrap()["generalSettings"]
                ["ccliDisplayLocation"]
                == "last"
    });
    visual.simulate_keystrokes("left");
    app.wait(cx, |app, _| {
        let scene = output(app);
        scene["text"] == "Opening line" && scene["ccliSlide"].is_null()
    });
    for option in ["select-option-2", "select-option-3"] {
        click(&mut settings, "select-general-ccli-placement-trigger");
        click(&mut settings, option);
        app.wait(cx, |app, _| output(app)["ccliSlide"] == saved_template);
    }
    click(&mut settings, "general-ccli-enabled");
    app.wait(cx, |app, _| {
        let scene = output(app);
        scene["ccliSlide"].is_null() && scene["linkedTextContext"]["ccli"]["display"] == false
    });
    click(&mut settings, "general-ccli-enabled");
    click(&mut settings, "select-general-ccli-placement-trigger");
    click(&mut settings, "select-option-0");
    for _ in 0..32 {
        visual.simulate_keystrokes("left right");
    }
    visual.simulate_keystrokes("left");
    app.wait(cx, |app, cx| {
        output(app)["text"] == "Opening line"
            && cx.update(|cx| {
                let output = runtime.output.read(cx);
                output.error.is_none()
                    && output.device_error.is_none()
                    && output.link_error.is_none()
            })
    });
    assert!(app
        .host
        .state::<crate::output_process::OutputRoute>()
        .0
        .get()
        .unwrap()
        .attached());
    let (theme_id, theme_slide_id, item_id, slide_id) = cx.update(|cx| {
        let content = runtime.content.read(cx);
        let theme = &content.themes[0];
        (
            theme.id.clone(),
            theme.slides[0].0.clone(),
            runtime.ui.read(cx).selected_library_item_id.clone(),
            runtime.output.read(cx).live["liveSlideId"].clone(),
        )
    });
    cx.update(|cx| {
        crate::cues::actions::mutate(
            &runtime,
            &item_id,
            json!({"type":"setSlidesTheme", "slideIds":[slide_id],
            "assignment":format!("{theme_id}::{theme_slide_id}")}),
            cx,
        )
    });
    app.wait(cx, |app, _| {
        app.snapshot()["library"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == item_id)
            .unwrap()["slides"]
            .as_array()
            .unwrap()
            .iter()
            .any(|slide| {
                slide["id"] == slide_id
                    && slide["presentationThemeId"] == format!("{theme_id}::{theme_slide_id}")
            })
    });
    click(&mut visual, "cue-thumbnail-0");
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| {
        output(app)["lookThemes"]["presentationThemeId"] == format!("{theme_id}::{theme_slide_id}")
    });
    let original_layers = output(&app)["presentationThemeSlide"]["layers"].clone();
    visual.update(|window, cx| assert!(commands.run("open-theme-canvas", false, window, cx)));
    visual.run_until_parked();
    click(&mut visual, "button-theme-shape-tool");
    click(&mut visual, "canvas-shape-rectangle");
    visual.update(|window, cx| assert!(commands.run("close-canvas", false, window, cx)));
    visual.run_until_parked();
    let has_added_rectangle = |layers: &Value| {
        layers.as_array().is_some_and(|layers| {
            layers.len() > original_layers.as_array().unwrap().len()
                && layers.iter().any(|layer| layer["shape"] == "rectangle")
        })
    };
    app.wait(cx, |app, _| {
        app.snapshot()["themes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|theme| {
                theme["id"] == theme_id
                    && theme["slides"].as_array().unwrap().iter().any(|slide| {
                        slide["id"] == theme_slide_id && has_added_rectangle(&slide["layers"])
                    })
            })
    });
    assert_eq!(
        output(&app)["presentationThemeSlide"]["layers"],
        original_layers
    );
    visual.simulate_keystrokes("right left");
    app.wait(cx, |app, _| {
        output(app)["text"] == "Opening line"
            && output(app)["presentationThemeSlide"]["layers"] == original_layers
    });
    cx.update(|cx| {
        crate::cues::actions::mutate(
            &runtime,
            &item_id,
            json!({"type":"setSlidesTheme", "slideIds":[slide_id],
            "assignment":format!("{theme_id}::{theme_slide_id}")}),
            cx,
        )
    });
    app.wait(cx, |app, _| {
        app.snapshot()["library"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| {
                item["id"] == item_id
                    && item["slides"].as_array().unwrap().iter().any(|slide| {
                        slide["id"] == slide_id
                            && has_added_rectangle(&slide["presentationThemeSnapshot"]["layers"])
                    })
            })
    });
    click(&mut visual, "cue-thumbnail-0");
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| {
        has_added_rectangle(&output(app)["presentationThemeSlide"]["layers"])
    });
    let controls = visual.debug_bounds("transition-mode-slide").unwrap();
    visual.simulate_click(controls.center(), Default::default());
    visual.run_until_parked();
    app.wait(cx, |app, _| {
        output(app)["slideTransition"]["transition"]["effectId"]
            == orbit_host::native_transitions::DISSOLVE_ID
    });
    app.wait(cx, |app, _| {
        app.snapshot()["slideTransition"]["effectId"] == orbit_host::native_transitions::DISSOLVE_ID
    });
    let release = support::hold_workspace_writes(&app, cx);
    let controls = visual.debug_bounds("transition-mode-slide").unwrap();
    visual.simulate_click(
        gpui::point(controls.left() + gpui::px(12.), controls.center().y),
        Default::default(),
    );
    visual.run_until_parked();
    app.wait(cx, |app, _| output(app)["slideTransition"].is_null());
    assert_eq!(
        app.snapshot()["slideTransition"]["effectId"],
        orbit_host::native_transitions::DISSOLVE_ID,
        "The output must cut before the workspace write is released"
    );
    release.send(()).unwrap();
    app.wait(cx, |app, _| app.snapshot()["slideTransition"].is_null());
    let item_id = cx.update(|cx| runtime.ui.read(cx).selected_library_item_id.clone());
    let slide_id = cx.update(|cx| runtime.output.read(cx).live["liveSlideId"].clone());
    cx.update(|cx| {
        crate::cues::actions::mutate(
            &runtime,
            &item_id,
            json!({"type":"setTransition", "transition":crate::transitions::fade(1.3)}),
            cx,
        )
    });
    app.wait(cx, |app, _| {
        app.snapshot()["library"][0]["transition"]["durationSeconds"] == 1.3
    });
    assert!(output(&app)["slideTransition"].is_null());
    click(&mut visual, "cue-thumbnail-0");
    app.wait(cx, |app, _| {
        output(app)["slideTransition"]["transition"]["durationSeconds"] == 1.3
    });
    cx.update(|cx| crate::cues::actions::mutate(&runtime, &item_id,
        json!({"type":"setTransition", "slideId":slide_id, "transition":{"effectId":orbit_host::native_transitions::CUT_ID, "durationSeconds":0}}), cx));
    app.wait(cx, |app, _| {
        app.snapshot()["library"][0]["slides"][0]["transition"]["effectId"]
            == orbit_host::native_transitions::CUT_ID
    });
    assert_eq!(
        output(&app)["slideTransition"]["transition"]["durationSeconds"],
        1.3
    );
    click(&mut visual, "cue-thumbnail-0");
    app.wait(cx, |app, _| {
        output(app)["slideTransition"]["transition"]["effectId"]
            == orbit_host::native_transitions::CUT_ID
    });
    for slide in [Some(slide_id), None] {
        let mut operation = json!({"type":"setTransition", "transition":null});
        if let Some(slide) = slide {
            operation["slideId"] = slide;
        }
        cx.update(|cx| crate::cues::actions::mutate(&runtime, &item_id, operation, cx));
    }
    app.wait(cx, |app, _| {
        let item = &app.snapshot()["library"][0];
        item["transition"].is_null() && item["slides"][0]["transition"].is_null()
    });
    click(&mut visual, "cue-thumbnail-0");
    app.wait(cx, |app, _| output(app)["slideTransition"].is_null());
    visual.update(|window, cx| window.simulate_next_frame(cx));
    let controls = visual.debug_bounds("transition-mode-slide").unwrap();
    visual.simulate_click(controls.center(), Default::default());
    visual.run_until_parked();
    app.wait(cx, |app, _| {
        output(app)["slideTransition"]["transition"]["effectId"]
            == orbit_host::native_transitions::DISSOLVE_ID
    });
    // Interleave real native edits at the exact revision boundary, rather than depending on thread timing.
    struct ConcurrentEdits<'a> {
        host: &'a orbit_host::Host,
        workspace: String,
        calls: std::cell::Cell<usize>,
    }
    impl crate::output::protocol::Target for ConcurrentEdits<'_> {
        fn call(&self, method: &str, args: Vec<Value>) -> Result<Value, String> {
            let call = self.calls.get() + 1;
            self.calls.set(call);
            self.host.edit_operator_output(&self.workspace, |live| {
                live["activeMessageText"] = json!(format!("Concurrent edit {call}"));
                Ok(())
            })?;
            self.host.invoke(method, args)
        }
    }
    let (mut pending, workspace) = cx.update(|cx| {
        runtime.output.update(cx, |state, cx| {
            state.edit_live(|live| live["stageMessage"] = json!("Pending scene edit"));
            cx.notify();
            (
                (**state.snapshot.as_ref().unwrap()).clone(),
                runtime.content.read(cx).workspace_path.clone(),
            )
        })
    });
    pending["stageMessage"] = json!("Pending scene edit");
    let target = ConcurrentEdits {
        host: &app.host,
        workspace,
        calls: std::cell::Cell::new(0),
    };
    let delivery = crate::output::protocol::Protocol::default()
        .send(
            &target,
            crate::output::protocol::Snapshot {
                state: std::sync::Arc::new(pending),
                theme_source: std::sync::Arc::new(json!({})),
            },
        )
        .unwrap();
    let crate::output::protocol::Delivery::Contended(patch) = delivery else {
        panic!("Concurrent native edits must yield before accepting an outdated scene");
    };
    assert_eq!(patch["activeMessageText"], "Concurrent edit 3");
    assert_eq!(target.calls.get(), 3);
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            let state = runtime.output.read(cx);
            state.error.is_none()
                && state.snapshot.as_ref().is_some_and(|snapshot| {
                    snapshot["stageMessage"] == "Pending scene edit"
                        && snapshot["activeMessageText"] == "Concurrent edit 3"
                })
        })
    });
    visual.simulate_keystrokes("f2");
    app.wait(cx, |app, _| output(app)["text"] == "");
    assert!(cx.update(|cx| runtime.output.read(cx).error.is_none()));
    click(&mut visual, "cue-thumbnail-0");
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| output(app)["text"] == "Opening line");

    let release = support::hold_workspace_writes(&app, cx);
    click(&mut visual, "button-cue-new-slide");
    app.wait(cx, |app, cx| {
        app.visual(cx).debug_bounds("cue-thumbnail-2").is_some()
    });
    click(&mut visual, "cue-thumbnail-1");
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| output(app)["text"] == "Closing line");
    visual.simulate_keystrokes("left");
    app.wait(cx, |app, _| output(app)["text"] == "Opening line");
    visual.simulate_keystrokes("right");
    app.wait(cx, |app, _| output(app)["text"] == "Closing line");
    visual.simulate_keystrokes("f2");
    app.wait(cx, |app, _| output(app)["text"] == "");
    click(&mut visual, "cue-thumbnail-0");
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| output(app)["text"] == "Opening line");
    click(&mut visual, "cue-thumbnail-2");
    visual.simulate_keystrokes("enter f1");
    app.wait(cx, |app, _| output(app)["text"] == "");
    assert_eq!(
        app.snapshot()["library"][0]["slides"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    release.send(()).unwrap();
    app.wait(cx, |app, _| {
        app.snapshot()["library"][0]["slides"]
            .as_array()
            .unwrap()
            .len()
            == 3
    });
    assert!(cx.update(|cx| runtime.output.read(cx).live["liveSlideId"].is_null()));
}

#[gpui::test]
fn media_thumbnails_and_video_start_preserve_the_outgoing_picture(cx: &mut TestAppContext) {
    use gpui::{ExternalPaths, FileDropEvent};
    let source = support::Folder::new();
    let image = source.0.join("Still.png");
    image::RgbaImage::from_pixel(3840, 2160, image::Rgba([24, 48, 72, 255]))
        .save(&image)
        .unwrap();
    let mut app = Scenario::new(cx, true, seed);
    let runtime = app.runtime(cx);
    cx.update(|cx| {
        crate::output::windows::mutate_config(
            &runtime,
            json!({"type":"add","screenType":"audience","baseLabel":"Media output"}),
            cx,
        )
    });
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime.output.read(cx).settings["screenConfig"]
                .as_object()
                .is_some_and(|screens| screens.values().any(|config| config["type"] == "audience"))
        })
    });

    let canvas_screen = cx.update(|cx| {
        runtime.output.read(cx).settings["screenConfig"]
            .as_object()
            .unwrap()
            .iter()
            .find(|(_, screen)| screen["type"] == "audience")
            .unwrap()
            .0
            .clone()
    });
    cx.update(|cx| {
        crate::output::windows::mutate_config(
            &runtime,
            json!({"type":"update", "screenId":canvas_screen,
            "patch":{"canvasSize":{"width":1920,"height":1080}}}),
            cx,
        )
    });
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime
                .output
                .read(cx)
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| {
                    snapshot["screenConfig"][&canvas_screen]["canvasSize"]["width"] == 1920
                })
        })
    });

    let video = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/propresenter/orbit-int12-video.mp4");
    let mut visual = app.visual(cx);
    let position = visual.debug_bounds("region-media").unwrap().center();
    visual.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths(vec![image, video].into()),
    });
    visual.simulate_event(FileDropEvent::Submit { position });
    visual.run_until_parked();
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime.content.read(cx).workspace["media"]
                .as_array()
                .is_some_and(|media| media.len() == 2)
        })
    });
    let path = json!(app.workspace.0.join("workspace.sqlite3"));
    let snapshot = app
        .host
        .invoke("readWorkspaceSnapshot", vec![path.clone()])
        .unwrap();
    let mut media = snapshot["workspace"]["media"].clone();
    let clip = media
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|item| item["type"] == "video")
        .unwrap();
    let thumbnail = app.workspace.0.join("Media/Thumbnails/stored.png");
    std::fs::create_dir_all(thumbnail.parent().unwrap()).unwrap();
    image::RgbaImage::from_pixel(16, 9, image::Rgba([90, 120, 150, 255]))
        .save(&thumbnail)
        .unwrap();
    clip["thumbnailFile"] = json!("Thumbnails/stored.png");
    clip["thumbnailTimeSeconds"] = json!(0.2);
    clip["backgroundTransition"] = json!("fade:0.5:Dissolve");
    clip["backgroundBehavior"] = json!("background");
    clip["backgroundPlayback"] = json!("loop");
    clip["mediaHardwareDecoding"] = json!("disabled");
    clip["mediaTransport"] = json!({"inSeconds":0.2,"outSeconds":4.000005,"rate":1,"delaySeconds":1,"retrigger":"restart"});
    app.host
        .invoke(
            "saveMediaSettings",
            vec![path, media, snapshot["revision"].clone()],
        )
        .unwrap();
    app.restart(cx);
    let loaded = app.snapshot();
    let stored = loaded["media"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "video")
        .unwrap();
    let preview = app
        .host
        .render_media_thumbnail(
            app.workspace.0.join("workspace.sqlite3").to_str().unwrap(),
            stored,
        )
        .unwrap();
    assert_eq!(preview.get_pixel(0, 0).0, [90, 120, 150, 255]);
    assert!(app
        .host
        .render_media_thumbnail(
            app.workspace.0.join("workspace.sqlite3").to_str().unwrap(),
            &json!({"type":"video"})
        )
        .is_err());
    std::fs::remove_file(thumbnail).unwrap();
    app.restart(cx);
    for item in app.snapshot()["media"].as_array().unwrap() {
        let selector =
            Box::leak(format!("media-thumbnail-{}", item["id"].as_str().unwrap()).into_boxed_str());
        assert!(
            app.visual(cx).debug_bounds(selector).is_some(),
            "missing thumbnail: {selector}"
        );
    }
    assert!(app.visual(cx).debug_bounds("first-page-loading").is_none());
    assert!(app
        .visual(cx)
        .debug_bounds("program-preview-ready")
        .is_some());
    let prepared_media = app.snapshot()["media"].as_array().unwrap().clone();
    app.wait(cx, |app, _| {
        let local = app
            .host
            .invoke("getMediaPreparationStatus", vec![])
            .unwrap();
        let remote =
            crate::state::runtime::output_call(&app.host, "getMediaPreparationStatus", vec![])
                .unwrap();
        [local, remote].into_iter().all(|status| {
            status["pending"] == false
                && prepared_media.iter().all(|item| {
                    status["ready"].as_array().unwrap().iter().any(|entry| {
                        entry["path"] == item["sourcePath"]
                            && (item["type"] != "video"
                                || entry["startSeconds"].as_f64() == Some(0.2))
                    })
                })
        })
    });
    let status = app
        .host
        .invoke("getMediaPreparationStatus", vec![])
        .unwrap();
    assert!(status["bytes"].as_u64().unwrap() <= status["budgetBytes"].as_u64().unwrap());
    assert_eq!(status["errors"], json!([]));
    for invalid in [
        json!([{"path":"relative.mp4","kind":"video","startSeconds":0}]),
        json!([{"path":prepared_media[0]["sourcePath"],"kind":"audio","startSeconds":0}]),
        json!([{"path":prepared_media[0]["sourcePath"],"kind":"video","startSeconds":-1}]),
        json!([{"path":prepared_media[0]["sourcePath"],"kind":"image","startSeconds":0,"unexpected":true}]),
        json!([{"path":prepared_media[0]["sourcePath"],"kind":"video","startSeconds":1,"standby":{"loopInput":true,"hardwareDisabled":false}}]),
    ] {
        assert!(
            crate::state::runtime::output_call(&app.host, "prepareMedia", vec![invalid]).is_err()
        );
    }
    let initial_image_hits = status["imageHits"].as_u64().unwrap();
    let initial_video_hits = status["videoHits"].as_u64().unwrap();
    let clip = app.snapshot()["media"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "video")
        .unwrap()
        .clone();
    let clip_id = clip["id"].as_str().unwrap();
    let screen = app.snapshot()["screenConfig"]
        .as_object()
        .unwrap()
        .iter()
        .find(|(_, config)| config["type"] == "audience")
        .unwrap()
        .0
        .clone();
    let scene = |app: &Scenario| {
        let mut content =
            crate::state::runtime::output_call(&app.host, "getOutputContent", vec![json!(screen)])?;
        let playback = crate::state::runtime::output_call(
            &app.host,
            "getNativeMediaPlayback",
            vec![json!(screen)],
        )?;
        content["backgroundPlaybackState"] = playback["playback"].clone();
        Ok::<Value, String>(content)
    };
    let compositor =
        std::cell::RefCell::new(orbit_host::native_compositor::NativeCompositor::new_preview());
    let render = |app: &Scenario| {
        compositor
            .borrow_mut()
            .try_render_layered_for("media-workflow", &scene(app).unwrap(), 64, 36)
            .unwrap()
            .flatten()
    };
    let still = app.snapshot()["media"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["title"] == "Still")
        .unwrap()
        .clone();
    let mut visual = app.visual(cx);
    click(
        &mut visual,
        &format!("media-item-{}", still["id"].as_str().unwrap()),
    );
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| {
        scene(app).is_ok_and(|scene| scene["backgroundMediaType"] == "image")
    });
    let outgoing = render(&app);
    assert_eq!(scene(&app).unwrap()["canvasViewport"]["width"], 1920);
    app.wait(cx, |app, _| {
        app.host
            .invoke("getOutputContent", vec![json!(screen)])
            .is_ok_and(|content| content["backgroundMediaType"] == "image")
    });
    let square = app.host.render_output_bgra_frame(&screen, 32, 32).unwrap();
    assert_eq!(
        &square.pixels[..4],
        &[0, 0, 0, 0],
        "A full canvas must retain transparent letterboxing for a different consumer aspect ratio"
    );

    let center = (16 * square.width + 16) * 4;
    assert_eq!(
        &square.pixels[center..center + 4],
        &[72, 48, 24, 255],
        "The fitted canvas must preserve its image inside the letterbox"
    );
    assert!(
        app.host
            .invoke("getMediaPreparationStatus", vec![])
            .unwrap()["imageHits"]
            .as_u64()
            .unwrap()
            > initial_image_hits
    );
    let clip_selector = Box::leak(format!("media-item-{clip_id}").into_boxed_str());
    let prepared =
        crate::state::runtime::output_call(&app.host, "getMediaPreparationStatus", vec![]).unwrap();
    support::click_animated(&mut visual, clip_selector);
    app.wait_animated(cx, |app, _| {
        scene(app).is_ok_and(|scene| scene["backgroundMediaType"] == "video")
    });
    assert_eq!(
        scene(&app).unwrap()["backgroundMediaHardwareDecoding"],
        "disabled"
    );
    let playback = scene(&app).unwrap()["backgroundPlaybackState"].clone();
    assert_eq!(playback["outSeconds"], 4.);
    assert!(playback["loop"].is_null());
    assert!(playback["error"].is_null());
    let activated =
        crate::state::runtime::output_call(&app.host, "getMediaPreparationStatus", vec![]).unwrap();
    assert_eq!(
        activated["metadataLoads"], prepared["metadataLoads"],
        "Taking prepared media must reuse its probed metadata"
    );
    assert!(
        activated["metadataHits"].as_u64().unwrap() > prepared["metadataHits"].as_u64().unwrap()
    );
    let waiting = render(&app);
    assert_eq!(
        waiting.pixels, outgoing.pixels,
        "The previous picture must remain while video is delayed or decoding"
    );
    app.wait_animated(cx, |app, _| {
        scene(app).is_ok_and(|scene| scene["backgroundPlaybackState"]["delayed"] == false)
    });
    let first = render(&app);
    assert_eq!(
        first.pixels, outgoing.pixels,
        "Loading must not consume the fade before the first incoming frame"
    );
    app.wait_animated(cx, |app, _| render(app).pixels != outgoing.pixels);
    assert!(
        app.host
            .invoke("getMediaPreparationStatus", vec![])
            .unwrap()["videoHits"]
            .as_u64()
            .unwrap()
            > initial_video_hits,
        "Prepared video was not consumed: scene={}, cache={}",
        scene(&app).unwrap(),
        app.host
            .invoke("getMediaPreparationStatus", vec![])
            .unwrap()
    );
    let control = |action, position| {
        crate::state::runtime::output_call(
            &app.host,
            "controlPlayback",
            vec![json!({"layer":"media","action":action,"position":position})],
        )
        .unwrap();
    };
    let before_pause = scene(&app).unwrap()["backgroundPlaybackState"].clone();
    control("pause", 0.0);
    let paused = scene(&app).unwrap()["backgroundPlaybackState"].clone();
    assert_eq!(paused["status"], "paused");
    assert_eq!(paused["clockRevision"], before_pause["clockRevision"]);

    assert!(app
        .host
        .invoke(
            "controlPlayback",
            vec![json!({"layer":"media","action":"seek","position":0.7,"prepareSeek":true})],
        )
        .is_err());
    for selection in [json!({"invalid": true}), json!(9_007_199_254_740_991_u64)] {
        let invalid = selection.is_object();
        let outcome = crate::state::runtime::control_playback(
            &app.host,
            json!({"layer":"media","action":"seek","position":0.7,"mediaSelectionId":selection}),
        );
        if invalid {
            assert!(outcome.is_err());
        } else {
            assert!(outcome.unwrap()["revision"].is_null());
        }
    }
    crate::state::runtime::control_playback(
        &app.host,
        json!({"layer":"media","action":"seek","position":0.7,"mediaSelectionId":paused["selectionId"]}),
    )
    .unwrap();
    let sought = scene(&app).unwrap()["backgroundPlaybackState"].clone();
    assert_ne!(sought["clockRevision"], paused["clockRevision"]);
    assert!(sought["currentTime"].as_f64().unwrap() > 2.8);
    let mut seek_preview = orbit_host::native_compositor::NativeCompositor::new_preview();
    let mut resize_scene = scene(&app).unwrap();
    for (width, height) in [(64, 36), (112, 63), (80, 45)] {
        let frame = seek_preview
            .try_render_preview_for("media-seek-first-frame", &resize_scene, width, height)
            .unwrap();
        assert_eq!((frame.width, frame.height), (width, height));
        assert!(
            frame
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[..3] != [0, 0, 0]),
            "The video must be visible on the first frame after seeking and at {width}x{height}"
        );
        // The size changes must use the active decoder even once the prepared seek frame is gone.
        resize_scene["backgroundPlaybackState"]
            .as_object_mut()
            .unwrap()
            .remove("seekStart");
    }
    let preview = app
        .host
        .invoke("getNativeMediaPlayback", vec![json!(screen)])
        .unwrap();
    assert_eq!(preview["playback"]["selectionId"], sought["selectionId"]);
    assert!(preview["playback"]["currentTime"].as_f64().unwrap() > 2.8);
    control("play", 0.0);
    let resumed = scene(&app).unwrap()["backgroundPlaybackState"].clone();
    assert_eq!(resumed["status"], "playing");
    assert_eq!(resumed["clockRevision"], sought["clockRevision"]);

    support::click_animated(&mut visual, clip_selector);
    app.wait_animated(cx, |app, _| {
        scene(app).is_ok_and(|content| {
            let playback = &content["backgroundPlaybackState"];
            playback["selectionId"] != resumed["selectionId"]
                && playback["currentTime"].as_f64() == Some(0.2)
        })
    });
    cx.update(|cx| {
        for window in cx.windows() {
            window
                .update(cx, |_, window, _| window.remove_window())
                .unwrap();
        }
    });
}
