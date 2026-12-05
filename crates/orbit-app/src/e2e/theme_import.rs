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
    assert_eq!(
        presentations_only["stats"]["proPresenterVersions"],
        json!(["7.16.2"])
    );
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
    let row = Box::leak(format!("menu-item-{}", legacy.themes[0].title).into_boxed_str());
    assert!(visual.debug_bounds(row).is_some());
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
    let (theme, first, second, other_theme) = cx.update(|cx| {
        let theme = &runtime.content.read(cx).themes[0];
        (
            theme.id.clone(),
            theme.slides[0].0.clone(),
            theme.slides[1].0.clone(),
            runtime.content.read(cx).themes[1].id.clone(),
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
    for (from, before) in [
        (second_tile, first_tile),
        (first_tile, second_tile),
        (second_tile, first_tile),
    ] {
        let source = visual.debug_bounds(from).unwrap().center();
        let destination = visual.debug_bounds(before).unwrap();
        let target = gpui::point(destination.center().x, destination.top() + gpui::px(3.));
        visual.simulate_mouse_down(source, gpui::MouseButton::Left, Default::default());
        visual.simulate_mouse_move(target, Some(gpui::MouseButton::Left), Default::default());
        visual.run_until_parked();
        assert!(visual.debug_bounds("canvas-reorder-marker").is_some());
        visual.simulate_mouse_up(target, gpui::MouseButton::Left, Default::default());
        visual.run_until_parked();
        assert!(
            visual.debug_bounds(from).unwrap().top() < visual.debug_bounds(before).unwrap().top()
        );
    }

    let theme_row =
        Box::leak(format!("collection-row-editor-theme-collection-{theme}").into_boxed_str());
    let other_row =
        Box::leak(format!("collection-row-editor-theme-collection-{other_theme}").into_boxed_str());
    let menus = cx.update(|cx| {
        let themes = &runtime.content.read(cx).themes;
        [theme.as_str(), other_theme.as_str()].map(|id| {
            let item = themes.iter().find(|theme| theme.id == id).unwrap();
            format!("menu-item-{}", item.title)
        })
    });
    let picker = visual.debug_bounds("theme-select").unwrap();
    let plus = visual.debug_bounds("button-new-slide").unwrap();
    assert_eq!(picker.center().y, plus.center().y);
    assert!(picker.right() <= plus.left());
    click(&mut visual, "theme-select");
    assert!(visual.debug_bounds("menu-item-New Theme").is_some());
    click(&mut visual, &menus[1]);
    click(&mut visual, "theme-select");
    click(&mut visual, &menus[0]);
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
            && slides[2]["name"] == "Background save"
            && slides[2]["backgroundEnabled"] == false
            && slides[1]["layers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|layer| layer["name"] == "Pen Stroke")
    });
    super::support::context(&mut visual, second_tile);
    click(&mut visual, "menu-item-Rename");
    assert!(visual.debug_bounds("canvas-slide-rename").is_some());
    visual.simulate_input("Uncommitted name");
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(visual.debug_bounds("canvas-slide-rename").is_none());
    super::support::context(&mut visual, second_tile);
    click(&mut visual, "menu-item-Rename");
    visual.simulate_input("Renamed layout");
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| {
        app.snapshot()["themes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| {
                entry["id"] == theme
                    && entry["slides"][0]["id"] == second
                    && entry["slides"][0]["name"] == "Renamed layout"
            })
    });
    click(&mut visual, "theme-select");
    click(&mut visual, "menu-item-Manage Themes");
    super::support::context(&mut visual, other_row);
    click(&mut visual, "menu-item-Rename");
    assert!(visual
        .debug_bounds("collection-rename-editor-theme-collection")
        .is_some());
    visual.simulate_input("Managed theme");
    visual.simulate_keystrokes("enter");
    app.wait(cx, |app, _| {
        app.snapshot()["themes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["id"] == other_theme && entry["title"] == "Managed theme")
    });
    let source = visual.debug_bounds(other_row).unwrap().center();
    let row = visual.debug_bounds(theme_row).unwrap();
    let target = gpui::point(row.center().x, row.top() + gpui::px(3.));
    visual.simulate_mouse_down(source, gpui::MouseButton::Left, Default::default());
    visual.simulate_mouse_move(
        source + gpui::point(gpui::px(10.), gpui::px(0.)),
        Some(gpui::MouseButton::Left),
        Default::default(),
    );
    visual.simulate_mouse_move(target, Some(gpui::MouseButton::Left), Default::default());
    visual.run_until_parked();
    assert!(visual
        .debug_bounds("collection-drop-editor-theme-collection")
        .is_some());
    visual.simulate_mouse_up(target, gpui::MouseButton::Left, Default::default());
    app.wait(cx, |app, _| {
        let themes = app.snapshot()["themes"].as_array().unwrap().clone();
        let index = |id: &str| themes.iter().position(|entry| entry["id"] == id).unwrap();
        index(&other_theme) < index(&theme)
    });
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    click(&mut visual, "theme-select");
    click(&mut visual, "menu-item-New Theme");
    visual.simulate_input("New editor theme");
    click(&mut visual, "button-theme-dialog-submit");
    app.wait(cx, |app, _| {
        app.snapshot()["themes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["title"] == "New editor theme")
    });

    click(&mut visual, "theme-select");
    click(&mut visual, "menu-item-Manage Themes");
    super::support::context(&mut visual, other_row);
    click(&mut visual, "menu-item-Duplicate");
    app.wait(cx, |app, _| {
        app.snapshot()["themes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["title"] == "Managed theme (Copy)")
    });
    let workspace = app.snapshot();
    let copy = workspace["themes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["title"] == "Managed theme (Copy)")
        .unwrap();
    let copy_row = Box::leak(
        format!(
            "collection-row-editor-theme-collection-{}",
            copy["id"].as_str().unwrap()
        )
        .into_boxed_str(),
    );
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime
                .content
                .read(cx)
                .themes
                .iter()
                .any(|entry| entry.title == "Managed theme (Copy)")
        })
    });
    visual.run_until_parked();
    if visual
        .debug_bounds("collection-popup-editor-theme-collection")
        .is_none()
    {
        click(&mut visual, "theme-select");
        click(&mut visual, "menu-item-Manage Themes");
    }
    super::support::context(&mut visual, copy_row);
    click(&mut visual, "menu-item-Delete");
    click(
        &mut visual,
        "button-collection-delete-confirm-editor-theme-collection",
    );
    app.wait(cx, |app, _| {
        app.snapshot()["themes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["title"] != "Managed theme (Copy)")
    });
}

#[gpui::test]
fn theme_media_action_is_editable_and_fires_on_take(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, true, |host| {
        super::seed(host);
        let path =
            host.invoke("getSettings", vec![]).unwrap()["presenterOrbitWorkspacePath"].clone();
        let snapshot = host
            .invoke("readWorkspaceSnapshot", vec![path.clone()])
            .unwrap();
        let image = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/propresenter/orbit-int12-image.png");
        host.invoke(
            "saveMediaSettings",
            vec![
                path,
                json!([{"id":"theme-action-image","title":"Theme action image","type":"image",
                    "libraryId":"default-graphics","sourcePath":image}]),
                snapshot["revision"].clone(),
            ],
        )
        .unwrap();
    });
    let runtime = app.runtime(cx);
    let (theme_id, layout_id) = cx.update(|cx| {
        let theme = &runtime.content.read(cx).themes[0];
        (theme.id.clone(), theme.slides[0].0.clone())
    });
    let workspace = app.snapshot();
    let item = &workspace["library"][0];
    let asset_path = workspace["media"]
        .as_array()
        .unwrap()
        .iter()
        .find(|asset| asset["id"] == "theme-action-image")
        .unwrap()["sourcePath"]
        .clone();
    let item_id = item["id"].as_str().unwrap().to_owned();
    let slide_id = item["slides"][0]["id"].as_str().unwrap().to_owned();
    let assignment = format!("{theme_id}::{layout_id}");
    let commands = cx.update(|cx| app.main.view.read(cx).commands.clone());
    let mut visual = app.visual(cx);
    visual.update(|window, cx| assert!(commands.run("open-theme-canvas", false, window, cx)));
    visual.run_until_parked();
    assert!(visual.debug_bounds("canvas-layout-fields").is_some());
    assert!(visual.debug_bounds("canvas-background-enabled").is_some());
    assert!(visual.debug_bounds("object-field-text").is_none());
    click(&mut visual, "button-theme-media-action-add");
    click(&mut visual, "select-theme-media-action-picker-trigger");
    click(&mut visual, "select-option-1");
    assert!(visual
        .debug_bounds("button-theme-media-action-remove")
        .is_some());
    click(&mut visual, "button-theme-media-action-inspect");
    assert!(visual.debug_bounds("media-inspector-tab-bar").is_some());
    click(&mut visual, "dialog-close");
    assert!(visual.debug_bounds("canvas-layout-fields").is_some());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(750));
    app.wait(cx, |app, _| {
        app.snapshot()["themes"][0]["slides"][0]["actions"][0]["targetId"] == "theme-action-image"
    });

    cx.update(|cx| {
        crate::cues::actions::mutate(
            &runtime,
            &item_id,
            json!({"type":"setSlidesTheme", "slideIds":[slide_id], "assignment":assignment}),
            cx,
        )
    });
    app.wait(cx, |app, cx| {
        app.snapshot()["library"][0]["slides"][0]["presentationThemeId"] == assignment
            && app
                .host
                .state::<crate::output_process::OutputRoute>()
                .0
                .get()
                .unwrap()
                .attached()
            && cx.update(|cx| runtime.output.read(cx).committed_revision > 0)
    });
    let screen = cx.update(|cx| {
        crate::output::view::screens(runtime.output.read(cx).snapshot.as_ref().unwrap())[0]
            .0
            .clone()
    });
    visual.update(|window, cx| assert!(commands.run("close-canvas", false, window, cx)));
    visual.run_until_parked();
    click(&mut visual, "document-0");
    app.wait(cx, |app, cx| {
        app.visual(cx).debug_bounds("cue-thumbnail-0").is_some()
    });
    orbit_host::start_tickers(&app.host).unwrap();
    click(&mut visual, "cue-thumbnail-0");
    visual.simulate_keystrokes("enter");
    app.wait_animated(cx, |app, _| {
        crate::state::runtime::output_call(&app.host, "getOutputContent", vec![json!(screen)])
            .is_ok_and(|scene| {
                scene["lookThemes"]["presentationThemeId"] == assignment
                    && scene["backgroundMediaType"] == "image"
                    && scene["backgroundMediaPath"] == asset_path
            })
    });
    visual.update(|window, cx| assert!(commands.run("open-theme-canvas", false, window, cx)));
    visual.run_until_parked();
    click(&mut visual, "button-theme-media-action-remove");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(750));
    app.wait(cx, |app, _| {
        app.snapshot()["themes"][0]["slides"][0]["actions"] == json!([])
    });
}

#[gpui::test]
fn canvas_toolbar_adds_web_and_video_fills_and_saves_menu_choices(cx: &mut TestAppContext) {
    assert_canvas_caret_layout();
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

    let viewport = visual.update(|window, _| window.viewport_size());
    let short = gpui::size(viewport.width, gpui::px(300.));
    click(&mut visual, "button-canvas-fill-type");
    assert!(visual.debug_bounds("menu-item-Color").is_some());
    visual.simulate_resize(short);
    visual.run_until_parked();
    let first = visual.debug_bounds("menu-item-Color").unwrap();
    assert!(first.top() >= gpui::px(0.));
    visual.simulate_event(gpui::ScrollEvent {
        position: first.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-600.))),
        ..Default::default()
    });
    visual.run_until_parked();
    let last = visual
        .debug_bounds("menu-item-Capture Status Color")
        .unwrap();
    assert!(last.top() >= gpui::px(0.) && last.bottom() <= short.height);
    click(&mut visual, "menu-item-Capture Status Color");
    tick_save(cx);
    app.wait(cx, |app, _| {
        last_layer(app)["fillType"] == "capture-status-color"
    });
    visual.simulate_resize(viewport);
    visual.run_until_parked();

    click(&mut visual, "button-canvas-fill-type");
    assert!(visual
        .debug_bounds("menu-item-Planning Center Live")
        .is_none());
    assert!(visual.debug_bounds("menu-item-Slide Object").is_some());
    assert!(visual.debug_bounds("menu-item-Screen Preview").is_some());
    click(&mut visual, "menu-item-Background Effect");
    let parent = visual.debug_bounds("menu-item-Background Effect").unwrap();
    let child = visual.debug_bounds("menu-item-Background Invert").unwrap();
    assert!(child.right() <= parent.left() || child.left() >= parent.right());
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

    click(&mut visual, "button-video-details");
    assert!(visual.debug_bounds("editor-fill-dialog-fields").is_some());
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();

    let theme = app.snapshot()["themes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|theme| theme["id"] == theme_id)
        .unwrap()
        .clone();
    let count = theme["slides"][0]["layers"].as_array().unwrap().len();
    let last = Box::leak(format!("canvas-object-{}", count - 1).into_boxed_str());
    let previous = Box::leak(format!("canvas-object-{}", count - 2).into_boxed_str());
    let outline = Box::leak(format!("canvas-additional-selection-{}", count - 1).into_boxed_str());
    click(&mut visual, last);
    let point = visual.debug_bounds(previous).unwrap().center();
    visual.simulate_click(
        point,
        gpui::Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    visual.run_until_parked();
    assert!(visual.debug_bounds(outline).is_some());
    let point = visual.debug_bounds(last).unwrap().center();
    visual.simulate_click(
        point,
        gpui::Modifiers {
            control: true,
            ..Default::default()
        },
    );
    visual.run_until_parked();
    assert!(visual.debug_bounds(outline).is_none());
    click(&mut visual, last);

    click(&mut visual, "button-theme-shape-tool");
    click(&mut visual, "canvas-shape-rectangle");
    tick_save(cx);
    app.wait(cx, |app, _| last_layer(app)["shape"] == "rectangle");
    assert!(visual.debug_bounds("canvas-radius-handle").is_none());
    let plain_selection = visual.debug_bounds("canvas-selected-bounds").unwrap();
    let plain_bounds = last_layer(&app)["bounds"].clone();
    let width = visual.debug_bounds("object-field-strokeWidth").unwrap();
    visual.simulate_click(
        gpui::point(width.left() + gpui::px(12.), width.top() + gpui::px(10.)),
        Default::default(),
    );
    super::support::primary_shortcut(&mut visual, "a");
    visual.simulate_input("30");
    visual.run_until_parked();
    tick_save(cx);
    app.wait(cx, |app, _| {
        last_layer(app)["stroke"]
            .as_str()
            .is_some_and(|stroke| stroke.starts_with("30px"))
    });
    app.wait(cx, |app, cx| {
        app.visual(cx)
            .debug_bounds("canvas-selected-bounds")
            .is_some_and(|outline| outline.size.width > plain_selection.size.width + gpui::px(4.))
    });
    assert_eq!(last_layer(&app)["bounds"], plain_bounds);

    click(&mut visual, "button-theme-shape-tool");
    click(&mut visual, "canvas-shape-rounded-rect");
    tick_save(cx);
    app.wait(cx, |app, _| last_layer(app)["shape"] == "rounded-rect");
    let handle = visual
        .debug_bounds("canvas-radius-handle")
        .unwrap()
        .center();
    let selection = visual.debug_bounds("canvas-selected-bounds").unwrap();
    assert!((handle.y - selection.top()).abs() <= gpui::px(1.));
    let target = gpui::point(handle.x + selection.size.height * 0.22, handle.y);
    let release = super::support::hold_workspace_writes(&app, cx);
    visual.simulate_mouse_down(handle, gpui::MouseButton::Left, Default::default());
    for (direction, selector) in [
        (-1., "canvas-radius-value-0"),
        (1., "canvas-radius-value-100"),
    ] {
        let end = gpui::point(
            handle.x + selection.size.height * 0.55 * direction,
            handle.y,
        );
        visual.simulate_mouse_move(end, Some(gpui::MouseButton::Left), Default::default());
        visual.run_until_parked();
        let readout = visual.debug_bounds(selector).unwrap();
        assert!(readout.bottom() < selection.top());
    }
    visual.simulate_mouse_move(target, Some(gpui::MouseButton::Left), Default::default());
    visual.run_until_parked();
    assert!(
        visual
            .debug_bounds("canvas-radius-handle")
            .unwrap()
            .center()
            .x
            > handle.x
    );
    assert_eq!(
        visual.debug_bounds("canvas-selected-bounds"),
        Some(selection)
    );
    assert!(last_layer(&app)["shapeSettings"]["roundness"].is_null());
    visual.simulate_mouse_move(
        gpui::point(handle.x + selection.size.height * 0.55, handle.y),
        Some(gpui::MouseButton::Left),
        Default::default(),
    );
    visual.run_until_parked();
    assert!(visual.debug_bounds("canvas-radius-value-100").is_some());
    visual.simulate_mouse_up(target, gpui::MouseButton::Left, Default::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("canvas-radius-value-100").is_none());
    release.send(()).unwrap();
    app.wait(cx, |app, _| {
        let layer = last_layer(app);
        layer["shape"] == "rounded-rect"
            && layer["shapeSettings"]["roundness"]
                .as_f64()
                .is_some_and(|value| value > 0.2 && value <= 1.)
    });

    click(&mut visual, "button-theme-shape-tool");
    click(&mut visual, "canvas-shape-star");
    let star_points = visual.debug_bounds("object-field-starPoints").unwrap();
    let number = gpui::point(star_points.right() - gpui::px(40.), star_points.center().y);
    visual.simulate_click(number, Default::default());
    super::support::primary_shortcut(&mut visual, "a");
    visual.simulate_input("8");
    visual.run_until_parked();
    tick_save(cx);
    app.wait(cx, |app, _| {
        let layer = last_layer(app);
        layer["shape"] == "star" && layer["shapeSettings"]["points"] == 8
    });

    let selection = visual.debug_bounds("canvas-selected-bounds").unwrap();
    let controls = visual.debug_bounds("canvas-star-points").unwrap();
    assert!(controls.top() > selection.bottom());
    let slider = visual.debug_bounds("canvas-star-points-slider").unwrap();
    let position = gpui::point(slider.left() + slider.size.width * 0.25, slider.center().y);
    visual.simulate_click(position, Default::default());
    visual.run_until_parked();
    tick_save(cx);
    app.wait(cx, |app, _| {
        last_layer(app)["shapeSettings"]["points"]
            .as_u64()
            .is_some_and(|points| points > 8 && points < 256)
    });

    let number = visual.debug_bounds("canvas-star-points-number").unwrap();
    visual.simulate_click(
        gpui::point(number.left() + gpui::px(12.), number.center().y),
        Default::default(),
    );
    super::support::primary_shortcut(&mut visual, "a");
    visual.simulate_input("10");
    visual.run_until_parked();
    tick_save(cx);
    app.wait(cx, |app, _| {
        last_layer(app)["shapeSettings"]["points"] == 10
    });

    click(&mut visual, "number-stepper-theme-field-starPoints-up");
    visual.run_until_parked();
    tick_save(cx);
    app.wait(cx, |app, _| {
        last_layer(app)["shapeSettings"]["points"] == 11
    });

    for removed in [
        "object-field-shapeVisibilityEnabled",
        "object-field-text",
        "object-field-name",
        "object-field-locked",
        "button-rename-object",
        "button-delete-object",
    ] {
        assert!(visual.debug_bounds(removed).is_none(), "{removed}");
    }
    let visibility = visual
        .debug_bounds("object-conditional-visibility")
        .unwrap();
    visual.simulate_click(
        gpui::point(visibility.left() + gpui::px(8.), visibility.center().y),
        Default::default(),
    );
    visual.run_until_parked();
    assert!(visual
        .debug_bounds("select-theme-field-visibilityCriterion-trigger")
        .is_some());
    click(&mut visual, "button-visibility-add");
    click(&mut visual, "button-visibility-add-0");
    let first = visual
        .debug_bounds("select-theme-field-visibilityKind:0-trigger")
        .unwrap();
    let second = visual
        .debug_bounds("select-theme-field-visibilityKind:1-trigger")
        .unwrap();
    assert!(second.top() >= first.bottom());
    click(&mut visual, "button-visibility-remove-0");
    assert!(visual
        .debug_bounds("select-theme-field-visibilityKind:1-trigger")
        .is_none());

    let before_edit = last_layer(&app);
    let object_bounds = visual.debug_bounds("canvas-selected-bounds").unwrap();
    let position = object_bounds.center();
    visual.simulate_event(gpui::MouseDownEvent {
        position,
        button: gpui::MouseButton::Left,
        click_count: 2,
        first_mouse: false,
        modifiers: Default::default(),
    });
    visual.simulate_event(gpui::MouseUpEvent {
        position,
        button: gpui::MouseButton::Left,
        click_count: 2,
        modifiers: Default::default(),
    });
    visual.run_until_parked();
    let edit_bounds = visual.debug_bounds("canvas-object-text-editor").unwrap();
    assert!(edit_bounds.contains(&object_bounds.center()));
    visual.simulate_input("Typed on the canvas");
    visual.run_until_parked();
    tick_save(cx);
    app.wait(cx, |app, _| {
        let layer = last_layer(app);
        layer["text"] == "Typed on the canvas"
            && layer["bounds"] == before_edit["bounds"]
            && layer["textStyle"] == before_edit["textStyle"]
            && layer["hidden"] == false
            && layer["visibilityLink"]["conditions"]
                .as_array()
                .is_some_and(|conditions| conditions.len() == 1)
    });
    assert_eq!(
        visual.debug_bounds("canvas-object-text-editor"),
        Some(edit_bounds)
    );
    let visibility = visual
        .debug_bounds("object-conditional-visibility")
        .unwrap();
    visual.simulate_click(
        gpui::point(
            visibility.left() + gpui::px(8.),
            visibility.top() + gpui::px(12.),
        ),
        Default::default(),
    );
    tick_save(cx);
    app.wait(cx, |app, _| last_layer(app)["visibilityLink"].is_null());
    visual.simulate_click(edit_bounds.center(), Default::default());
    super::support::primary_shortcut(&mut visual, "a");
    visual.run_until_parked();
    assert!(visual
        .debug_bounds("canvas-object-text-selection")
        .is_some());

    let tabs = visual.debug_bounds("canvas-inspector-tabs").unwrap();
    visual.simulate_click(tabs.center(), Default::default());
    visual.run_until_parked();
    click(&mut visual, "number-stepper-theme-field-fontSize-up");
    assert!(visual
        .debug_bounds("canvas-object-text-selection")
        .is_some());
    tick_save(cx);
    app.wait(cx, |app, _| {
        last_layer(app)["textStyle"]["fontSize"].is_number()
    });
    assert!(visual
        .debug_bounds("canvas-object-text-selection")
        .is_some());
    visual.simulate_click(edit_bounds.center(), Default::default());
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(visual.debug_bounds("canvas-object-text-editor").is_none());

    let workspace = app.snapshot();
    let theme = workspace["themes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|theme| theme["id"] == theme_id)
        .unwrap();
    let index = theme["slides"][0]["layers"].as_array().unwrap().len() - 1;
    let name_selector = Box::leak(format!("canvas-object-name-{index}").into_boxed_str());
    let position = visual.debug_bounds(name_selector).unwrap().center();
    visual.simulate_event(gpui::MouseDownEvent {
        position,
        button: gpui::MouseButton::Left,
        click_count: 2,
        first_mouse: false,
        modifiers: Default::default(),
    });
    visual.simulate_event(gpui::MouseUpEvent {
        position,
        button: gpui::MouseButton::Left,
        click_count: 2,
        modifiers: Default::default(),
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("canvas-object-rename").is_some());
    assert!(visual.debug_bounds("button-theme-dialog-submit").is_none());
    visual.simulate_input("Named star");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert!(visual.debug_bounds(name_selector).is_some());
    tick_save(cx);
    app.wait(cx, |app, _| {
        let layer = last_layer(app);
        layer["name"] == "Named star" && layer["text"] == "Typed on the canvas"
    });

    super::support::context(&mut visual, name_selector);
    click(&mut visual, "menu-item-Rename");
    assert!(visual.debug_bounds("canvas-object-rename").is_some());
    assert!(visual.debug_bounds("button-theme-dialog-submit").is_none());
    visual.simulate_input("Discarded name");
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(visual.debug_bounds(name_selector).is_some());
    tick_save(cx);
    assert_eq!(last_layer(&app)["name"], "Named star");
}

fn assert_canvas_caret_layout() {
    use orbit_host::native_compositor::{CanvasRenderKind, NativeCompositor};

    let mut slide = json!({
        "width": 640, "height": 360, "backgroundEnabled": false,
        "layers": [{
            "id": "text", "type": "Text", "text": "Wide é\nSecond line", "usePresentationText": false,
            "bounds": {"x": 80, "y": 80, "width": 480, "height": 200},
            "textStyle": {"fontSize": 36, "textHorizontalAlign": "center", "textVerticalAlign": "middle"},
        }],
    });
    let mut compositor = NativeCompositor::new_static_preview();
    let mut render = |slide: &Value| {
        compositor
            .render_canvas(
                slide,
                None,
                640,
                360,
                Some((0, true)),
                CanvasRenderKind::Presentation,
            )
            .unwrap()
            .text_layout
    };
    let plain = render(&slide);
    let first = plain.carets.iter().find(|caret| caret.offset == 0).unwrap();
    let one = plain.carets.iter().find(|caret| caret.offset == 1).unwrap();
    let next = plain
        .carets
        .iter()
        .find(|caret| caret.offset == "Wide é\n".len())
        .unwrap();
    assert!(first.top.0 > 80. && first.top.1 > 80.);
    assert!(one.top.0 > first.top.0 && one.top.1 == first.top.1);
    assert!(next.top.1 > first.top.1);
    let span = plain
        .spans
        .iter()
        .find(|span| span.start.offset == 0 && span.end.offset == 1)
        .unwrap();
    assert_eq!((span.start.top, span.end.top), (first.top, one.top));

    slide["layers"][0]["rotation"] = json!(90);
    let rotated = render(&slide);
    let turned = rotated
        .carets
        .iter()
        .find(|caret| caret.offset == 0)
        .unwrap();
    assert!((turned.top.0 - (320. - (first.top.1 - 180.))).abs() < 1.);
    assert!((turned.top.1 - (180. + (first.top.0 - 320.))).abs() < 1.);
    assert!(turned.bottom.0 < turned.top.0);
    let rotated_span = rotated
        .spans
        .iter()
        .find(|span| span.start.offset == 0 && span.end.offset == 1)
        .unwrap();
    assert_eq!(rotated_span.start.top, turned.top);
    assert!(rotated_span.end.top.1 > rotated_span.start.top.1);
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
