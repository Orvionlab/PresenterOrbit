use gpui::{px, MouseButton, Point, TestAppContext, VisualTestContext};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

use super::support::{click, click_animated, context, Folder, Scenario};

#[gpui::test]
fn media_bin_drops_update_items_or_insert_at_the_marked_gap(cx: &mut TestAppContext) {
    let files = Folder::new();
    let asset = files.0.join("asset.png");
    image::RgbaImage::from_pixel(8, 8, image::Rgba([45, 80, 120, 255]))
        .save(&asset)
        .unwrap();
    let video = files.0.join("loop.mp4");
    let fixture = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=red:s=64x36:r=25:d=1.2",
            "-f",
            "lavfi",
            "-i",
            "color=blue:s=64x36:r=25:d=1.2",
            "-filter_complex",
            "concat=n=2:v=1:a=0",
            "-c:v",
            "mpeg4",
        ])
        .arg(&video)
        .output()
        .unwrap();
    assert!(
        fixture.status.success(),
        "{}",
        String::from_utf8_lossy(&fixture.stderr)
    );
    let mut app = Scenario::new(cx, true, |host| {
        let path =
            host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
        let loaded = host
            .invoke("readWorkspaceSnapshot", vec![path.clone()])
            .unwrap();
        let mut props = loaded["workspace"].clone();
        for title in ["Prop", "Prop-1"] {
            props = orbit_host::plan_props_mutation(
                &props,
                &json!({"type":"create","baseTitle":title}),
            )
            .unwrap()
            .workspace;
        }
        let media =
            json!({"id":"drop-image","type":"image","title":"Drop image","sourcePath":asset});
        let revision = host.invoke("saveWorkspaceContent", vec![
            path.clone(),
            json!({
                "media": [media, {"id":"drop-video","type":"video","title":"Drop video","sourcePath":video,
                    "backgroundEndBehavior":"black"}],
                "props": props["props"],
                "macros": [
                    {"id":"second","title":"Macro-1","actions":[],"collectionIds":["test"]},
                    {"id":"first","title":"Macro","actions":[
                        {"id":"clear-before","type":"clear","targetLayer":"messages"},
                        {"id":"media-before","type":"media","targetId":"drop-image"},
                        {"id":"clear-after","type":"clear","targetLayer":"announcements"},
                        {"id":"media-after","type":"media","targetId":"drop-image"}
                    ],"collectionIds":["test"]}
                ],
                "macroCollections": [{"id":"test","title":"Test","macroOrder":["first","second"]}]
            }),
            loaded["revision"].clone(),
        ]).unwrap()["revision"].clone();
        assert!(host.invoke("mutateProps", vec![
            path.clone(),
            json!({"type":"addMedia","mediaId":"drop-image","folder":"","placement":"before"}),
            revision.clone(),
        ]).unwrap_err().contains("Target prop id is required"));
        assert!(host.invoke("mutateProps", vec![
            path,
            json!({"type":"addMedia","mediaId":"drop-video","folder":"","placement":"end",
                "videoPlayback":{"playback":"PLAYBACK_BEHAVIOR_LOOP","softLoop":true,"softLoopDuration":0}}),
            revision,
        ]).unwrap_err().contains("Soft loop duration must be positive"));
    });

    app.wait(cx, |app, cx| {
        app.visual(cx)
            .debug_bounds("media-item-drop-image")
            .is_some()
    });
    let runtime = app.runtime(cx);
    app.wait(cx, |_, cx| {
        cx.update(|cx| runtime.output.read(cx).committed_revision > 0)
    });
    let screen = cx.update(|cx| {
        crate::output::view::screens(runtime.output.read(cx).snapshot.as_ref().unwrap())[0]
            .0
            .clone()
    });
    let scene = |app: &Scenario| {
        crate::state::runtime::output_call(&app.host, "getOutputContent", vec![json!(screen)])
            .unwrap_or(Value::Null)
    };
    let playback = |app: &Scenario| {
        crate::state::runtime::output_call(&app.host, "getNativeMediaPlayback", vec![json!(screen)])
            .map_or(Value::Null, |value| value["playback"].clone())
    };
    let mut visual = app.visual(cx);
    let (release, queued) = std::sync::mpsc::channel();
    let path = app.workspace.0.join("workspace.sqlite3");
    let _hold_save = runtime.lanes.workspace(&path.to_string_lossy(), move |_| {
        queued
            .recv_timeout(Duration::from_secs(15))
            .map_err(|error| error.to_string())?;
        Ok(json!({}))
    });
    context(&mut visual, "media-item-drop-video");
    hover(&mut visual, "menu-item-Loop Behavior");
    assert!(visual.debug_bounds("menu-item-Soft Loop…").is_none());
    hover(&mut visual, "menu-item-End Behavior");
    assert!(visual
        .debug_bounds("menu-item-Black after Last Frame")
        .is_some());
    hover(&mut visual, "menu-item-Playback Behavior");
    click(&mut visual, "menu-item-Loop");
    context(&mut visual, "media-item-drop-video");
    hover(&mut visual, "menu-item-End Behavior");
    assert!(visual
        .debug_bounds("menu-item-Black after Last Frame")
        .is_none());
    hover(&mut visual, "menu-item-Playback Behavior");
    click(&mut visual, "menu-item-Loop for Play Count…");
    click(&mut visual, "button-media-loop-save");
    context(&mut visual, "media-item-drop-video");
    hover(&mut visual, "menu-item-Loop Behavior");
    click(&mut visual, "menu-item-Soft Loop…");
    click(&mut visual, "button-media-loop-save");
    release.send(()).unwrap();
    app.wait(cx, |app, _| {
        let snapshot = app.snapshot();
        let options = &snapshot["media"][1]["mediaTransport"]["loopOptions"];
        options["count"] == 2
            && options["crossfadeSeconds"] == 1.0
            && snapshot["media"][1]["backgroundEndBehavior"] == "black"
    });
    click_animated(&mut visual, "media-item-drop-video");
    app.wait_animated(cx, |app, _| {
        let content = scene(app);
        content["backgroundPlayback"] == "loop"
            && content["backgroundTransport"]["loopOptions"]["count"] == 2
            && content["backgroundTransport"]["loopOptions"]["crossfadeSeconds"] == 1.0
    });
    cx.update(|cx| {
        crate::automation::run_operator(
            &runtime,
            vec![json!({"id":"clear-bin-video","type":"clear","targetLayer":"background"})],
            cx,
        )
    });
    app.wait_animated(cx, |app, _| scene(app)["backgroundMediaType"] == "");
    let first_prop = app.snapshot()["props"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let second_prop = app.snapshot()["props"][1]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let first_prop = Box::leak(format!("prop-row-{first_prop}").into_boxed_str());
    let second_prop = Box::leak(format!("prop-row-{second_prop}").into_boxed_str());
    click(&mut visual, "utility-tabs-4");
    let first = visual.debug_bounds(first_prop).unwrap();
    let second = visual.debug_bounds(second_prop).unwrap();
    drag(
        &mut visual,
        "media-item-drop-image",
        first.center(),
        "asset-drop-item",
    );
    app.wait(cx, |app, _| {
        app.snapshot()["props"][0]["slide"]["layers"][1]["mediaId"] == "drop-image"
    });
    let gap = Point::new((first.right() + second.left()) / 2., first.center().y);
    drag(
        &mut visual,
        "media-item-drop-image",
        gap,
        "asset-drop-insert",
    );
    app.wait(cx, |app, _| {
        let props = app.snapshot()["props"].clone();
        props[1]["title"] == "Prop-2"
            && props[1]["slide"]["layers"][0]["mediaId"] == "drop-image"
            && props[2]["title"] == "Prop-1"
    });
    let new_id = app.snapshot()["props"][1]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let presented = |app: &Scenario, cx: &mut TestAppContext| {
        cx.update(|cx| {
            app.main
                .view
                .read(cx)
                .props
                .read(cx)
                .presented_preview(&new_id, cx)
        })
    };
    app.wait(cx, |app, cx| presented(app, cx).is_some());
    let before = presented(&app, cx).unwrap();
    let new_row = Box::leak(format!("prop-row-{new_id}").into_boxed_str());
    let new_bounds = visual.debug_bounds(new_row).unwrap();
    let preview = Box::leak(format!("prop-preview-{new_id}").into_boxed_str());
    click(&mut visual, preview);
    app.wait(cx, |app, _| {
        scene(app)["propSlides"][0]["layers"][0]["mediaId"] == "drop-image"
    });
    let active = scene(&app)["propSlides"].clone();
    let revision = cx.update(|cx| runtime.output.read(cx).committed_revision);
    // The card itself remains a drop target even close to its edge.
    let to = Point::new(new_bounds.left() + px(2.), new_bounds.center().y);
    let video = visual
        .debug_bounds("media-item-drop-video")
        .unwrap()
        .center();
    let image = visual
        .debug_bounds("media-item-drop-image")
        .unwrap()
        .center();
    visual.simulate_mouse_down(video, MouseButton::Left, Default::default());
    std::thread::sleep(Duration::from_millis(460));
    move_drag(&mut visual, image);
    assert!(visual.debug_bounds("media-item-drop-line").is_some());
    finish_drag(&mut visual, to, "asset-drop-item");
    app.wait(cx, |app, cx| {
        let snapshot = app.snapshot();
        let layers = &snapshot["props"][1]["slide"]["layers"];
        layers[0]["mediaId"] == "drop-image"
            && layers[1]["mediaId"] == "drop-video"
            && presented(app, cx).is_some_and(|p| p != before)
            && cx.update(|cx| runtime.output.read(cx).committed_revision > revision)
    });
    assert_eq!(scene(&app)["propSlides"], active);
    let inherited = json!({
        "playback": "PLAYBACK_BEHAVIOR_LOOP_FOR_COUNT", "timesToLoop": 2,
        "softLoop": true, "softLoopDuration": 1.0, "endBehavior": "END_BEHAVIOR_STOP_ON_BLACK"
    });
    assert_eq!(
        app.snapshot()["props"][1]["slide"]["layers"][1]["propMedia"],
        inherited
    );
    click(&mut visual, preview);
    app.wait(cx, |app, _| scene(app)["propSlides"] == json!([]));
    click_animated(&mut visual, preview);
    app.wait_animated(cx, |app, _| {
        scene(app)["propSlides"][0]["layers"][1]["mediaId"] == "drop-video"
    });
    click_animated(&mut visual, preview);
    app.wait_animated(cx, |app, _| scene(app)["propSlides"] == json!([]));

    context(&mut visual, new_row);
    click(&mut visual, "menu-item-Edit");
    click(&mut visual, "canvas-object-1");
    click(
        &mut visual,
        "select-theme-field-propMedia.endBehavior-trigger",
    );
    click(&mut visual, "select-option-2");
    cx.executor().advance_clock(Duration::from_millis(750));
    app.wait(cx, |app, _| {
        let snapshot = app.snapshot();
        let layers = &snapshot["props"][1]["slide"]["layers"];
        layers[0].get("propMedia").is_none()
            && layers[1]["propMedia"]["timesToLoop"] == 2
            && layers[1]["propMedia"]["softLoopDuration"] == 1.0
            && layers[1]["propMedia"]["endBehavior"] == "END_BEHAVIOR_STOP_ON_CLEAR"
            && snapshot["media"][1]["backgroundEndBehavior"] == "black"
    });
    let commands = cx.update(|cx| app.main.view.read(cx).commands.clone());
    visual.update(|window, cx| assert!(commands.run("close-canvas", false, window, cx)));
    visual.run_until_parked();
    click_animated(&mut visual, preview);
    app.wait_animated(cx, |app, _| {
        scene(app)["propSlides"][0]["layers"][1]["propMedia"]["softLoop"] == true
    });
    let prop_scene = scene(&app);
    let mut compositor = orbit_host::native_compositor::NativeCompositor::new_preview();
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut blended = false;
    loop {
        let frame = compositor
            .try_render_preview_for("prop-playback", &prop_scene, 64, 36)
            .unwrap();
        let pixel = &frame.pixels[(18 * 64 + 32) * 4..][..3];
        blended |= pixel[0] > 60 && pixel[1] < 45 && pixel[2] > 60;
        if blended && pixel[0] > 95 && pixel[1] > 65 && pixel[2] < 65 {
            break;
        }
        assert!(Instant::now() < deadline, "Expected the prop to Soft Loop once and then reveal its image layer, got {pixel:?} (blended: {blended})");
        std::thread::sleep(Duration::from_millis(25));
    }
    click_animated(&mut visual, preview);
    app.wait_animated(cx, |app, _| scene(app)["propSlides"] == json!([]));

    click(&mut visual, "utility-tabs-5");
    click(&mut visual, "button-macro-table");
    let first = visual.debug_bounds("macro-entry-first").unwrap();
    drag(
        &mut visual,
        "media-item-drop-video",
        first.center(),
        "asset-drop-item",
    );
    app.wait(cx, |app, _| {
        let snapshot = app.snapshot();
        let Some(actions) = snapshot["macros"][1]["actions"].as_array() else {
            return false;
        };
        actions.len() == 3
            && actions[0]["id"] == "clear-before"
            && actions[1]["type"] == "media"
            && actions[1]["targetId"] == "drop-video"
            && actions[1]["id"] != "media-before"
            && actions[1]["details"]
                == json!({
                    "backgroundPlayback": "loop",
                    "backgroundEndBehavior": "black",
                    "mediaTransport": snapshot["media"][1]["mediaTransport"]
                })
            && actions[2]["id"] == "clear-after"
    });
    context(&mut visual, "macro-entry-first");
    hover(&mut visual, "menu-item-Edit Action: Drop video");
    let original_media = app.snapshot()["media"].clone();
    assert!(visual
        .debug_bounds("menu-item-Action settings...")
        .is_none());
    click(&mut visual, "menu-item-Inspector...");
    assert!(visual.debug_bounds("media-inspector-preview").is_some());
    assert!(visual.debug_bounds("media-inspector-tabs-3").is_some());
    click(&mut visual, "media-inspector-tabs-1");
    assert!(visual
        .debug_bounds("select-media-video-playback-trigger")
        .is_some());
    assert!(visual
        .debug_bounds("select-media-video-loop-style-trigger")
        .is_some());
    click(&mut visual, "select-media-video-loop-style-trigger");
    click(&mut visual, "select-option-0");
    app.wait(cx, |app, _| {
        app.snapshot()["macros"][1]["actions"][1]["details"]["mediaTransport"]["loopOptions"]
            ["crossfadeSeconds"]
            .is_null()
    });
    click(&mut visual, "select-media-video-loop-style-trigger");
    click(&mut visual, "select-option-1");
    click(&mut visual, "button-media-loop-save");
    app.wait(cx, |app, _| {
        app.snapshot()["macros"][1]["actions"][1]["details"]["mediaTransport"]["loopOptions"]
            ["crossfadeSeconds"]
            == 1.0
    });
    click(&mut visual, "select-backgroundEndBehavior-trigger");
    click(&mut visual, "select-option-2");
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(visual.debug_bounds("media-inspector-preview").is_none());
    app.wait(cx, |app, cx| {
        let snapshot = app.snapshot();
        let details = &snapshot["macros"][1]["actions"][1]["details"];
        details["mediaTransport"]["loopOptions"]["count"] == 2
            && details["mediaTransport"]["loopOptions"]["crossfadeSeconds"] == 1.0
            && details["backgroundEndBehavior"] == "clear"
            && snapshot["media"][1]["backgroundEndBehavior"] == "black"
            && app.visual(cx).debug_bounds("macro-entry-first").is_some()
    });
    context(&mut visual, "macro-entry-first");
    assert_eq!(app.snapshot()["media"], original_media);
    assert!(visual.debug_bounds("macro-media-foreground").is_some());
    hover(&mut visual, "menu-item-Edit Action: Drop video");
    assert!(visual.debug_bounds("menu-item-Inspector...").is_some());
    assert!(visual.debug_bounds("menu-item-Scaling").is_some());
    assert!(visual.debug_bounds("menu-item-Playback Behavior").is_some());
    assert!(visual.debug_bounds("menu-item-Loop Behavior").is_some());
    assert!(visual.debug_bounds("menu-item-End Behavior").is_some());
    hover(&mut visual, "menu-item-Behaviour");
    click(&mut visual, "menu-item-Background");
    app.wait(cx, |app, _| {
        let snapshot = app.snapshot();
        snapshot["macros"][1]["actions"][1]["details"]["backgroundBehavior"] == "background"
            && snapshot["media"][1]["backgroundBehavior"] != "background"
    });
    context(&mut visual, "macro-entry-first");
    assert!(visual.debug_bounds("macro-media-background").is_some());
    hover(&mut visual, "menu-item-Edit Action: Drop video");
    hover(&mut visual, "menu-item-Playback Behavior");
    click(&mut visual, "menu-item-Loop for Time…");
    visual.simulate_keystrokes("2");
    click(&mut visual, "button-editor-save");
    app.wait(cx, |app, cx| {
        let snapshot = app.snapshot();
        let details = &snapshot["macros"][1]["actions"][1]["details"];
        details["backgroundPlayback"] == "loop"
            && details["mediaTransport"]["loopOptions"]["count"].is_null()
            && details["mediaTransport"]["loopOptions"]["seconds"] == 2
            && app.visual(cx).debug_bounds("macro-entry-first").is_some()
    });
    click_animated(&mut visual, "macro-entry-first");
    app.wait_animated(cx, |app, _| {
        scene(app)["backgroundTransport"]["loopOptions"]["seconds"] == 2.0
            && playback(app)["loopLimitReached"] == true
    });
    cx.update(|cx| {
        crate::automation::run_operator(
            &runtime,
            vec![json!({"id":"clear-video","type":"clear","targetLayer":"background"})],
            cx,
        );
    });
    app.wait_animated(cx, |app, _| scene(app)["backgroundMediaType"] == "");
    context(&mut visual, "macro-entry-first");
    hover(&mut visual, "menu-item-Edit Action: Drop video");
    hover(&mut visual, "menu-item-Playback Behavior");
    click(&mut visual, "menu-item-Loop for Play Count…");
    click(&mut visual, "button-editor-save");
    app.wait(cx, |app, cx| {
        let snapshot = app.snapshot();
        let details = &snapshot["macros"][1]["actions"][1]["details"];
        details["backgroundPlayback"] == "loop"
            && details["mediaTransport"]["loopOptions"]["count"] == 2
            && details["mediaTransport"]["loopOptions"]["seconds"].is_null()
            && app.visual(cx).debug_bounds("macro-entry-first").is_some()
    });
    context(&mut visual, "macro-entry-first");
    hover(&mut visual, "menu-item-Edit Action: Drop video");
    hover(&mut visual, "menu-item-Loop Behavior");
    click(&mut visual, "menu-item-Soft Loop…");
    click(&mut visual, "button-editor-save");
    app.wait(cx, |app, cx| {
        let snapshot = app.snapshot();
        let details = &snapshot["macros"][1]["actions"][1]["details"];
        details["mediaTransport"]["loopOptions"]["crossfadeSeconds"] == 1.0
            && details["mediaTransport"]["loopOptions"]["count"] == 2
            && app.visual(cx).debug_bounds("macro-entry-first").is_some()
    });
    context(&mut visual, "media-item-drop-video");
    hover(&mut visual, "menu-item-Playback Behavior");
    click(&mut visual, "menu-item-Loop for Time…");
    click(&mut visual, "button-media-loop-save");
    app.wait(cx, |app, _| {
        app.snapshot()["media"][1]["mediaTransport"]["loopOptions"]["seconds"] == 10.0
    });
    let second = visual.debug_bounds("macro-entry-second").unwrap();
    drag(
        &mut visual,
        "media-item-drop-video",
        Point::new(second.center().x, second.top() + px(1.)),
        "asset-drop-insert",
    );
    app.wait(cx, |app, _| {
        let snapshot = app.snapshot();
        let new = &snapshot["macros"][2];
        new["title"] == "Macro-2"
            && new["color"].is_string()
            && snapshot["macros"][1].get("color").is_none()
            && new["actions"][0]["targetId"] == "drop-video"
            && new["actions"][0]["details"]["backgroundPlayback"] == "loop"
            && new["actions"][0]["details"]["mediaTransport"]["loopOptions"]["seconds"] == 10.0
            && new["actions"][0]["details"]["mediaTransport"]["loopOptions"]["crossfadeSeconds"]
                == 1.0
            && new["actions"][0]["details"]["backgroundEndBehavior"] == "black"
            && snapshot["macros"][1]["actions"][1]["details"]["mediaTransport"]["loopOptions"]
                ["count"]
                == 2
            && snapshot["props"][1]["slide"]["layers"][1]["propMedia"]["timesToLoop"] == 2
            && snapshot["macroCollections"][0]["macroOrder"]
                == json!(["first", new["id"], "second"])
            && new["actions"]
                .as_array()
                .is_some_and(|actions| actions.len() == 1)
    });
    click_animated(&mut visual, "macro-entry-first");
    app.wait_animated(cx, |app, _| {
        scene(app)["backgroundTransport"]["loopOptions"]["crossfadeSeconds"] == 1.0
    });
    let mut content = scene(&app);
    assert_eq!(content["backgroundPlayback"], "loop");
    assert_eq!(content["backgroundTransport"]["loopOptions"]["count"], 2);
    app.wait_animated(cx, |app, _| {
        playback(app)["softLoop"]["progress"]
            .as_f64()
            .is_some_and(|value| value > 0. && value < 1.)
    });
    app.wait_animated(cx, |app, _| {
        let state = playback(app);
        state["status"] == "ended" && state["loopIteration"] == 1
    });

    content["backgroundPlaybackState"] = json!({
        "selectionId":content["backgroundSelectionId"],"status":"playing","clockRevision":1,
        "loopIteration":0,"currentTime":1.9,"duration":2.4,"rate":1,"inSeconds":0,
        "softLoop":{"time":0.5,"progress":0.5},
    });
    let mut compositor = orbit_host::native_compositor::NativeCompositor::new_preview();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let frame = compositor
            .try_render_preview_for("soft-loop", &content, 64, 36)
            .unwrap();
        let pixel = &frame.pixels[(18 * 64 + 32) * 4..][..3];
        if pixel[0] > 60 && pixel[1] < 45 && pixel[2] > 60 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Expected a blend of the blue tail and red head, got {pixel:?}"
        );
        std::thread::sleep(Duration::from_millis(16));
    }

    let active_media = scene(&app);
    let position = visual.debug_bounds("macro-entry-first").unwrap().center();
    visual.update(|window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                position,
                button: MouseButton::Right,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                position,
                button: MouseButton::Right,
                modifiers: Default::default(),
                click_count: 1,
            }),
            cx,
        );
    });
    for (selector, child) in [
        (
            "menu-item-Edit Action: Drop video",
            "menu-item-Playback Behavior",
        ),
        ("menu-item-Playback Behavior", "menu-item-Stop"),
    ] {
        app.wait_animated(cx, |app, cx| {
            app.visual(cx).debug_bounds(selector).is_some()
        });
        let position = visual.debug_bounds(selector).unwrap().center();
        visual.update(|window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position,
                    pressed_button: None,
                    modifiers: Default::default(),
                }),
                cx,
            );
        });
        app.wait_animated(cx, |app, cx| app.visual(cx).debug_bounds(child).is_some());
    }
    click_animated(&mut visual, "menu-item-Stop");
    app.wait_animated(cx, |app, _| {
        app.snapshot()["macros"][1]["actions"][1]["details"]["backgroundPlayback"] == "stop"
    });
    let edited = scene(&app);
    assert_eq!(
        edited["backgroundSelectionId"],
        active_media["backgroundSelectionId"]
    );
    assert_eq!(
        edited["backgroundTransport"],
        active_media["backgroundTransport"]
    );
    click_animated(&mut visual, "macro-entry-first");
    app.wait_animated(cx, |app, _| {
        let scene = scene(app);
        scene["backgroundSelectionId"] != active_media["backgroundSelectionId"]
            && scene["backgroundPlayback"] == "stop"
    });
    cx.update(|cx| {
        for window in cx.windows() {
            window
                .update(cx, |_, window, _| window.remove_window())
                .unwrap();
        }
    });
}

fn hover(visual: &mut VisualTestContext, selector: &'static str) {
    let position = visual.debug_bounds(selector).unwrap().center();
    visual.simulate_mouse_move(position, None, Default::default());
    visual.run_until_parked();
}

fn drag(
    visual: &mut VisualTestContext,
    source: &'static str,
    to: Point<gpui::Pixels>,
    marker: &'static str,
) {
    let from = visual.debug_bounds(source).unwrap().center();
    visual.simulate_mouse_down(from, MouseButton::Left, Default::default());
    finish_drag(visual, to, marker);
}

fn move_drag(visual: &mut VisualTestContext, to: Point<gpui::Pixels>) {
    for _ in 0..2 {
        visual.simulate_mouse_move(to, Some(MouseButton::Left), Default::default());
        visual.run_until_parked();
    }
}

fn finish_drag(visual: &mut VisualTestContext, to: Point<gpui::Pixels>, marker: &'static str) {
    move_drag(visual, to);
    assert!(visual.debug_bounds("media-item-drop-line").is_none());
    assert!(
        visual.debug_bounds(marker).is_some(),
        "Missing drop marker {marker}"
    );
    visual.simulate_mouse_up(to, MouseButton::Left, Default::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds(marker).is_none());
}
