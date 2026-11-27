use gpui::TestAppContext;
use serde_json::{json, Value};

use super::support::{click, Folder, Scenario};

#[gpui::test]
fn imported_slide_formatting_stays_out_of_the_theme_editor_catalog(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, false, |_| {});
    let existing = app.snapshot()["themes"].as_array().unwrap().len();
    assert!(existing > 0);
    let source = Folder::new();
    let library = source.0.join("Libraries/Test Library");
    std::fs::create_dir_all(&library).unwrap();
    std::fs::write(
        library.join("Layered.pro"),
        include_bytes!("../../../../tests/fixtures/propresenter/layered.pro"),
    )
    .unwrap();
    let import = |categories: Value| {
        app.host
            .invoke(
                "selectProPresenterWorkspace",
                vec![
                    json!(source.0),
                    json!({"libraries":["Test Library"],"categories":categories}),
                ],
            )
            .unwrap()["workspace"]
            .clone()
    };
    let presentations_only = import(json!([]));
    assert_eq!(presentations_only["stats"]["importedThemeCount"], 0);
    assert_eq!(
        orbit_host::authoring::reusable_themes(&presentations_only["themes"]).count(),
        existing,
    );
    let native = source.0.join("Themes/Native");
    std::fs::create_dir_all(&native).unwrap();
    std::fs::write(
        native.join("Theme"),
        include_bytes!("../../../../tests/fixtures/propresenter/Theme"),
    )
    .unwrap();
    let workspace = import(json!(["themes"]));
    assert_eq!(workspace["stats"]["importedThemeCount"], 1);
    let theme = orbit_host::authoring::reusable_themes(&workspace["themes"])
        .next()
        .unwrap();
    assert_eq!(theme["sourceType"], "propresenter");
    assert_eq!(
        orbit_host::authoring::reusable_themes(&workspace["themes"]).count(),
        1
    );
    let slide = workspace["library"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|item| item["slides"].as_array().unwrap())
        .find(|slide| {
            slide["presentationThemeId"]
                .as_str()
                .is_some_and(|assignment| {
                    orbit_host::authoring::is_imported_layout_assignment(
                        &workspace["themes"],
                        assignment,
                    )
                })
                && slide["presentationThemeSnapshot"]["layers"]
                    .as_array()
                    .is_some_and(|layers| !layers.is_empty())
        })
        .expect("The fixture has custom slide objects.");
    let assignment = slide["presentationThemeId"].as_str().unwrap();
    let composed = orbit_host::authoring::compose(
        slide,
        orbit_host::authoring::slide_theme(&workspace, slide),
    )
    .unwrap();
    assert!(!composed["layers"].as_array().unwrap().is_empty());
    let mut legacy = workspace.clone();
    for theme in legacy["themes"].as_array_mut().unwrap() {
        theme.as_object_mut().unwrap().remove("presentationOnly");
    }
    legacy["lastUsedPresentationThemeId"] = json!(assignment);
    let legacy = crate::collections::model::Snapshot::parse(&legacy).unwrap();
    assert_eq!(legacy.themes.len(), 1);
    assert!(legacy
        .last_used_theme
        .as_deref()
        .unwrap()
        .starts_with(&legacy.themes[0].id));

    app.restart(cx);
    let commands = cx.update(|cx| app.main.view.read(cx).commands.clone());
    let mut visual = app.visual(cx);
    visual.update(|window, cx| assert!(commands.run("open-theme-canvas", false, window, cx)));
    visual.run_until_parked();
    click(&mut visual, "theme-select");
    assert!(visual.debug_bounds("select-option-0").is_some());
    assert!(visual.debug_bounds("select-option-1").is_none());
}

#[gpui::test]
fn theme_slide_structure_saves_leave_the_canvas_editable(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, false, |_| {});
    assert!(app
        .host
        .invoke("selectThemeAssetFile", vec![json!({"title": ""})])
        .unwrap_err()
        .contains("label 'title' is required"));
    let runtime = app.runtime(cx);
    let (theme, first, second) = cx.update(|cx| {
        let theme = &runtime.content.read(cx).themes[0];
        (
            theme.id.clone(),
            theme.slides[0].0.clone(),
            theme.slides[1].0.clone(),
        )
    });
    let commands = cx.update(|cx| app.main.view.read(cx).commands.clone());
    let mut visual = app.visual(cx);
    visual.update(|window, cx| assert!(commands.run("open-theme-canvas", false, window, cx)));
    visual.run_until_parked();

    let release = super::support::hold_workspace_writes(&app, cx);
    click(&mut visual, "button-new-slide");
    visual.simulate_input("Background save");
    click(&mut visual, "button-theme-dialog-submit");
    assert!(visual.debug_bounds("canvas-document-name").is_none());

    let first_tile: &'static str = Box::leak(format!("authoring-slide-{first}").into_boxed_str());
    let second_tile: &'static str = Box::leak(format!("authoring-slide-{second}").into_boxed_str());
    let source = visual.debug_bounds(second_tile).unwrap().center();
    let destination = visual.debug_bounds(first_tile).unwrap();
    let target = gpui::point(destination.center().x, destination.top() + gpui::px(3.));
    visual.simulate_mouse_down(source, gpui::MouseButton::Left, Default::default());
    visual.simulate_mouse_move(target, Some(gpui::MouseButton::Left), Default::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("canvas-reorder-marker").is_some());
    visual.simulate_mouse_up(target, gpui::MouseButton::Left, Default::default());
    visual.run_until_parked();

    click(&mut visual, "theme-select");
    assert!(visual.debug_bounds("select-option-1").is_some());
    click(&mut visual, "select-option-1");
    click(&mut visual, "theme-select");
    click(&mut visual, "select-option-0");
    click(&mut visual, first_tile);
    click(&mut visual, "button-theme-pen");
    assert!(visual.debug_bounds("canvas-pen-hint").is_some());
    let canvas = visual.debug_bounds("canvas-slide-bounds").unwrap();
    let y = canvas.top() + canvas.size.height * 0.65;
    for x in [0.4, 0.6] {
        visual.simulate_click(
            gpui::point(canvas.left() + canvas.size.width * x, y),
            Default::default(),
        );
    }
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(visual.debug_bounds("canvas-pen-hint").is_none());
    assert!(visual.debug_bounds("canvas-selected-bounds").is_some());

    cx.executor()
        .advance_clock(std::time::Duration::from_millis(750));
    visual.run_until_parked();
    release.send(()).unwrap();
    app.wait(cx, |app, _| {
        let workspace = app.snapshot();
        let slides = workspace["themes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["id"] == theme)
            .unwrap()["slides"]
            .as_array()
            .unwrap();
        slides[0]["id"] == second
            && slides[1]["id"] == first
            && slides.last().unwrap()["name"] == "Background save"
            && slides[1]["layers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|layer| layer["name"] == "Pen Stroke")
    });
}

#[gpui::test]
fn canvas_toolbar_adds_web_and_video_fills_and_saves_menu_choices(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, false, |host| {
        let path =
            host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
        let snapshot = host
            .invoke("readWorkspaceSnapshot", vec![path.clone()])
            .unwrap();
        host.invoke(
            "saveWorkspaceContent",
            vec![
                path,
                json!({"videoInputs": [{"id": "test-video", "title": "Test input"}]}),
                snapshot["revision"].clone(),
            ],
        )
        .unwrap();
    });
    let runtime = app.runtime(cx);
    let theme_id = cx.update(|cx| runtime.content.read(cx).themes[0].id.clone());
    let last_layer = |app: &Scenario| {
        let workspace = app.snapshot();
        let theme = workspace["themes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|theme| theme["id"] == theme_id)
            .unwrap();
        theme["slides"][0]["layers"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone()
    };
    let tick_save = |cx: &mut TestAppContext| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(750))
    };
    let commands = cx.update(|cx| app.main.view.read(cx).commands.clone());
    let mut visual = app.visual(cx);
    visual.update(|window, cx| assert!(commands.run("open-theme-canvas", false, window, cx)));
    visual.run_until_parked();

    assert!(visual.debug_bounds("button-theme-new-ndi").is_none());
    click(&mut visual, "button-theme-new-web");
    assert!(visual.debug_bounds("canvas-document-name").is_none());
    assert!(visual.debug_bounds("object-field-webUrl").is_some());
    tick_save(cx);
    app.wait(cx, |app, _| {
        let layer = last_layer(app);
        layer["shape"] == "rectangle"
            && layer["fillType"] == "web"
            && layer["webUrl"] == "https://orvionlab.com"
    });

    click(&mut visual, "button-canvas-fill-type");
    assert!(visual
        .debug_bounds("menu-item-Planning Center Live")
        .is_none());
    assert!(visual.debug_bounds("menu-item-Slide Object").is_some());
    assert!(visual.debug_bounds("menu-item-Screen Preview").is_some());
    click(&mut visual, "menu-item-Background Effect");
    click(&mut visual, "menu-item-Background Invert");
    tick_save(cx);
    app.wait(cx, |app, _| {
        let layer = last_layer(app);
        layer["fillType"] == "background-effect" && layer["backgroundEffect"] == "invert"
    });

    click(&mut visual, "button-theme-new-video-input");
    click(&mut visual, "select-theme-field-videoInputSource-trigger");
    click(&mut visual, "select-option-1");
    tick_save(cx);
    app.wait(cx, |app, _| {
        let layer = last_layer(app);
        layer["fillType"] == "video-input" && layer["videoInputId"] == "test-video"
    });
}

#[gpui::test]
fn web_fill_tracks_the_drag_in_canvas_and_thumbnail(cx: &mut TestAppContext) {
    struct WebCapture;
    impl orbit_host::web_capture::WebCapture for WebCapture {
        fn frame(
            &self,
            url: &url::Url,
            size: (u32, u32),
        ) -> Result<Option<std::sync::Arc<image::DynamicImage>>, String> {
            if url.host_str() != Some("canvas-web.test") {
                return Ok(None);
            }
            let color = if size == (240, 135) {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            };
            Ok(Some(std::sync::Arc::new(image::DynamicImage::ImageRgba8(
                image::RgbaImage::from_pixel(size.0, size.1, image::Rgba(color)),
            ))))
        }
    }
    orbit_host::web_capture::install(std::sync::Arc::new(WebCapture));

    let layer = json!({
        "id": "test-web", "name": "Web fill", "type": "Shape", "shape": "rectangle",
        "fillType": "web", "webUrl": "https://canvas-web.test",
        "bounds": {"x":160,"y":120,"width":240,"height":135}
    });
    let slide = json!({"width":640,"height":360,"layers":[layer]});
    let still = orbit_host::native_compositor::render_slide_still(&slide, 160, 90).unwrap();
    let sample = ((40 * 160 + 50) * 4) as usize;
    assert_eq!(&still.pixels[sample..sample + 4], &[0, 0, 255, 255]);

    let mut app = Scenario::new(cx, false, |host| {
        let path =
            host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
        let snapshot = host
            .invoke("readWorkspaceSnapshot", vec![path.clone()])
            .unwrap();
        let mut theme = snapshot["workspace"]["themes"][0].clone();
        theme["slides"][0]["layers"] = json!([layer]);
        host.invoke("saveTheme", vec![path, theme, snapshot["revision"].clone()])
            .unwrap();
    });
    let commands = cx.update(|cx| app.main.view.read(cx).commands.clone());
    let mut visual = app.visual(cx);
    visual.update(|window, cx| assert!(commands.run("open-theme-canvas", false, window, cx)));
    visual.run_until_parked();
    assert!(visual.debug_bounds("button-theme-style-copy").is_none());
    assert!(visual.debug_bounds("button-theme-style-paste").is_none());
    click(&mut visual, "canvas-object-0");
    app.wait(cx, |app, cx| {
        app.visual(cx)
            .debug_bounds("active-thumb-plane-2")
            .is_some()
    });

    let canvas = visual.debug_bounds("canvas-plane-2").unwrap();
    let thumb = visual.debug_bounds("active-thumb-plane-2").unwrap();
    let selection = visual.debug_bounds("canvas-selected-bounds").unwrap();
    let delta = gpui::point(gpui::px(42.), gpui::px(24.));
    let pointer = selection.center();
    visual.simulate_mouse_down(pointer, gpui::MouseButton::Left, Default::default());
    visual.simulate_mouse_move(
        pointer + delta,
        Some(gpui::MouseButton::Left),
        Default::default(),
    );
    visual.run_until_parked();
    let canvas_moved = visual.debug_bounds("canvas-plane-2").unwrap();
    let thumb_moved = visual.debug_bounds("active-thumb-plane-2").unwrap();
    let selection_moved = visual.debug_bounds("canvas-selected-bounds").unwrap();
    let dx = canvas_moved.left() - canvas.left();
    let thumb_dx = thumb_moved.left() - thumb.left();
    assert!((f32::from(dx) - f32::from(delta.x)).abs() < 1.);
    assert!(
        (f32::from(thumb_dx) - f32::from(dx * (thumb.size.width / canvas.size.width))).abs() < 1.
    );
    assert!(f32::from(selection_moved.left() - selection.left() - dx).abs() < 1.);
    assert_eq!(
        app.snapshot()["themes"][0]["slides"][0]["layers"][0]["bounds"]["x"],
        160
    );
    visual.simulate_mouse_up(pointer + delta, gpui::MouseButton::Left, Default::default());
    app.wait(cx, |app, _| {
        app.snapshot()["themes"][0]["slides"][0]["layers"][0]["bounds"]["x"] != 160
    });
}
