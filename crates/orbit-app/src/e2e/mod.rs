//! Operator workflows through the real UI, host, workspace files, and output process on GPUI's test platform.
mod stage_import;
mod support;

use gpui::TestAppContext;
use serde_json::{json, Value};
use support::{click, context, Scenario};

fn seed(host: &orbit_host::Host) {
    let settings = host.invoke("getSettings", vec![]).unwrap();
    let path = settings["presenterOrbitWorkspacePath"].clone();
    let loaded = host.invoke("loadWorkspace", vec![path.clone()]).unwrap();
    host.invoke("mutatePresentationLibrary",vec![path,json!({"type":"createPresentation","libraryId":loaded["workspace"]["libraries"][0]["id"],"title":"Sunday service","content":"Opening line\n\nClosing line","splitMode":"paragraph","splitMarker":"","splitUnits":1,"playlistTitle":"Sunday"}),loaded["revision"].clone()]).unwrap();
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
    click(&mut visual, "document-0");
    app.wait(cx, |app, cx| {
        app.visual(cx).debug_bounds("cue-thumbnail-1").is_some()
    });

    let release = support::hold_workspace_writes(&app, cx);
    for _ in 0..2 {
        click(&mut visual, "button-cue-new-slide");
        assert!(visual.debug_bounds("cue-thumbnail-2").is_none());
    }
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
            == 4
    });
    app.wait(cx, |app, cx| {
        app.visual(cx).debug_bounds("cue-thumbnail-3").is_some()
    });
    let saved = app.snapshot();
    let slides = &saved["library"][0]["slides"];
    assert_eq!(slides[0]["content"], "Opening line");
    assert_eq!(slides[1]["content"], "Closing line");
    assert_ne!(slides[2]["id"], slides[3]["id"]);
    app.restart(cx);
    assert_eq!(app.snapshot()["library"], saved["library"]);
    assert!(app.visual(cx).debug_bounds("document-0").is_some());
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
}

#[gpui::test]
fn presentation_take_next_and_clear_reach_a_real_output_process(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, true, seed);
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
    click(&mut visual, "document-0");
    app.wait(cx, |app, cx| {
        app.visual(cx).debug_bounds("cue-thumbnail-1").is_some()
    });
    click(&mut visual, "cue-thumbnail-0");
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| output(app)["text"] == "Opening line");

    let release = support::hold_workspace_writes(&app, cx);
    click(&mut visual, "button-cue-new-slide");
    assert!(visual.debug_bounds("cue-thumbnail-2").is_none());
    click(&mut visual, "cue-thumbnail-1");
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| output(app)["text"] == "Closing line");
    visual.simulate_keystrokes("left");
    app.wait(cx, |app, _| output(app)["text"] == "Opening line");
    visual.simulate_keystrokes("right");
    app.wait(cx, |app, _| output(app)["text"] == "Closing line");
    visual.simulate_keystrokes("f2");
    app.wait(cx, |app, _| output(app)["text"] == "");
    release.send(()).unwrap();
    app.wait(cx, |app, _| {
        app.snapshot()["library"][0]["slides"]
            .as_array()
            .unwrap()
            .len()
            == 3
    });
    assert!(cx.update(|cx| runtime.output.read(cx).error.is_none()));
}
