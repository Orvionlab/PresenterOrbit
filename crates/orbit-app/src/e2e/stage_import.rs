use gpui::TestAppContext;
use serde_json::{json, Value};

use super::support::{Folder, Scenario};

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
                        "settings", "masks", "messages", "props"],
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
    assert_eq!(media.len(), 2);
    for (item, title) in media.iter().zip(["Migrated background", "New background"]) {
        assert_eq!(item["title"], title);
        assert_eq!(item["libraryId"], walk_in["id"]);
        assert_ne!(item["missing"], true);
    }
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
    assert_imported_text_reveals(&theme_layers.as_array().unwrap()[3..]);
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

#[gpui::test]
fn propresenter22_imports_a_local_sample_when_supplied(cx: &mut TestAppContext) {
    let Some(source) = std::env::var_os("PRESENTER_ORBIT_PROPRESENTER22_E2E_SOURCE") else {
        return;
    };
    let source = std::path::PathBuf::from(source);
    let app = Scenario::new(cx, false, |_| {});
    let destination = seed_stale_grouped_canvas(&app);
    let inventory = orbit_host::scan_pro_presenter_workspace_at(&source).unwrap();
    let libraries = inventory["libraries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["title"].clone())
        .collect::<Vec<_>>();
    let result = app
        .host
        .invoke(
            "selectProPresenterWorkspace",
            vec![
                json!(source),
                json!({"libraries": libraries, "categories": [
                    "playlists", "media", "themes", "stageLayouts", "props", "masks", "macros",
                    "messages", "groups", "timers", "presets", "settings"
                ]}),
            ],
        )
        .unwrap();
    app.host.invoke("loadWorkspace", vec![destination]).unwrap();
    let workspace = &result["workspace"];
    let count = |category: &str| workspace[category].as_array().unwrap().len();
    let slides: usize = workspace["library"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["slides"].as_array().unwrap().len())
        .sum();
    assert!(count("library") > 0 && slides > 0);
    assert!(workspace["library"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|item| item["slides"].as_array().unwrap())
        .any(|slide| slide["content"]
            .as_str()
            .is_some_and(|text| !text.trim().is_empty())));
    assert_eq!(workspace["stats"]["proPresenterStorage"], "sqlite-v1");
    assert!(workspace["mediaLibraries"]
        .as_array()
        .unwrap()
        .iter()
        .all(|library| matches!(library["mediaType"].as_str(), Some("graphics" | "audio"))));
    let default_media = workspace["media"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["libraryId"] == "default-graphics")
        .filter_map(|item| item["title"].as_str())
        .collect::<Vec<_>>();
    eprintln!("ProPresenter 22 sample Media > Default: {default_media:?}");
    for collection in ["playlist", "mediaLibraries"] {
        let root_titles = workspace[collection]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["parentId"] == "" || item["parentId"].is_null())
            .filter_map(|item| item["title"].as_str())
            .collect::<Vec<_>>();
        eprintln!("ProPresenter 22 sample top-level {collection}: {root_titles:?}");
    }
    eprintln!(
        "ProPresenter 22 sample imported: {} presentations, {slides} slides, {} playlists/folders, {} themes, {} stage layouts, {} timers, {} media items, {} diagnostics.",
        count("library"), count("playlist"), workspace["stats"]["importedThemeCount"],
        workspace["stats"]["importedStageLayoutCount"], count("countdownTimers"), count("media"), count("importWarnings"),
    );
    for warning in workspace["importWarnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
    {
        eprintln!("{warning}");
    }
}

#[gpui::test]
fn presentation_file_batch_uses_one_destination_and_reports_failures(cx: &mut TestAppContext) {
    let app = Scenario::new(cx, false, super::seed);
    let transfer = Folder::new();
    let source = transfer.0.join("Media.pro");
    std::fs::write(
        &source,
        include_bytes!("../../../../tests/fixtures/propresenter/media.pro"),
    )
    .unwrap();
    let missing = transfer.0.join("Missing.pro");
    let text = transfer.0.join("Imported reading.txt");
    std::fs::write(
        &text,
        "First paragraph

Second paragraph",
    )
    .unwrap();

    let path = json!(app.workspace.0.join("workspace.sqlite3"));
    let snapshot = app
        .host
        .invoke("readWorkspaceSnapshot", vec![path.clone()])
        .unwrap();
    let snapshot = app
        .host
        .invoke(
            "mutatePresentationLibrary",
            vec![
                path.clone(),
                json!({"type": "create", "baseTitle": "Import destination"}),
                snapshot["revision"].clone(),
            ],
        )
        .unwrap();
    let workspace = &snapshot["workspace"];
    let library_id = &snapshot["createdLibraryId"];
    let playlist_id = &workspace["playlist"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["title"] == "Sunday")
        .unwrap()["id"];
    let args = |sources: Value, playlist_id: &Value| {
        vec![
            path.clone(),
            json!({"sources": sources, "libraryId": library_id, "playlistId": playlist_id}),
            snapshot["revision"].clone(),
        ]
    };
    assert!(app
        .host
        .invoke(
            "importPresentationFiles",
            args(json!(["relative.pro"]), playlist_id)
        )
        .unwrap_err()
        .contains("absolute"));
    assert!(app
        .host
        .invoke(
            "importPresentationFiles",
            args(json!([source]), &json!("missing"))
        )
        .unwrap_err()
        .contains("playlist"));
    let answer = app
        .host
        .invoke(
            "importPresentationFiles",
            args(json!([source, missing, text]), playlist_id),
        )
        .unwrap();
    assert_eq!(answer["importedFiles"], 2);
    let failures = answer["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1);
    assert!(failures[0].as_str().unwrap().contains("Missing.pro"));
    assert!(answer["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|warning| warning.as_str().unwrap().contains("is unavailable")));

    let imported = app.snapshot();
    let destination = imported["libraries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|library| library["id"] == *library_id)
        .unwrap();
    let items = destination["itemIds"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let presentations = imported["library"].as_array().unwrap();
    assert!(presentations
        .iter()
        .any(|item| item["id"] == items[0] && !item["slides"].as_array().unwrap().is_empty()));
    let reading = presentations
        .iter()
        .find(|item| item["id"] == items[1])
        .unwrap();
    assert_eq!(reading["title"], "Imported reading");
    assert_eq!(reading["slides"].as_array().unwrap().len(), 2);
    let playlist = imported["playlist"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == *playlist_id)
        .unwrap();
    assert!(playlist["itemIds"].as_array().unwrap().ends_with(items));
}

#[gpui::test]
fn propresenter_workspace_import_warns_about_partial_outputs_and_relative_media(
    cx: &mut TestAppContext,
) {
    let app = Scenario::new(cx, false, |host| {
        let settings = host.invoke("getSettings", vec![]).unwrap();
        host.invoke(
            "saveSettings",
            vec![
                json!({"groupSettings":{
                    "1-1-1": {"name":"1-1-1","key":""},
                    "custom-verse": {"name":"Verse 8","key":"V"}
                }}),
                settings["settingsRevision"].clone(),
            ],
        )
        .unwrap();
    });
    let source = Folder::new();
    let library = source.0.join("Libraries/Imported");
    std::fs::create_dir_all(&library).unwrap();

    // Keep each protobuf string the same byte length so enclosing fields stay valid.
    let mut presentation =
        include_bytes!("../../../../tests/fixtures/propresenter/authentic-layered-21.pro").to_vec();
    for file in ["orbit-int12-image.png", "orbit-int12-video.mp4"] {
        let original = format!(r"C:\Users\Demo\Documents\ProPresenter\Media\Assets\{file}");
        let folder = format!(
            "Media/Assets/{}",
            "a".repeat(original.len() - file.len() - "Media/Assets//".len())
        );
        let relative = format!("{folder}/{file}");
        let offsets: Vec<_> = presentation
            .windows(original.len())
            .enumerate()
            .filter_map(|(offset, bytes)| (bytes == original.as_bytes()).then_some(offset))
            .collect();
        assert!(!offsets.is_empty());
        for offset in offsets {
            presentation[offset..offset + original.len()].copy_from_slice(relative.as_bytes());
        }
        if file.ends_with(".png") {
            std::fs::create_dir_all(source.0.join(folder)).unwrap();
            std::fs::write(
                source.0.join(&relative),
                include_bytes!("../../../../tests/fixtures/propresenter/orbit-int12-image.png"),
            )
            .unwrap();
        }
    }
    std::fs::write(library.join("Media.pro"), presentation).unwrap();

    fn message(field: u8, bytes: &[u8]) -> Vec<u8> {
        fn varint(mut value: usize, output: &mut Vec<u8>) {
            while value >= 128 {
                output.push((value as u8 & 127) | 128);
                value >>= 7;
            }
            output.push(value as u8);
        }
        let mut output = Vec::new();
        varint(usize::from(field) * 8 + 2, &mut output);
        varint(bytes.len(), &mut output);
        output.extend(bytes);
        output
    }
    let image = include_bytes!("../../../../tests/fixtures/propresenter/orbit-int12-image.png");
    for file in ["listed.png", "other.png", "theme.png", "stray.png"] {
        std::fs::write(source.0.join("Media/Assets").join(file), image).unwrap();
    }
    let media_element = |path| [message(2, &message(2, path)), message(5, &[])].concat();
    let playlist_cue = |title, path| {
        let action = message(20, &message(5, &media_element(path)));
        let cue = [message(2, title), message(10, &action)].concat();
        message(1, &message(5, &cue))
    };
    let playlist = |name, cues| {
        message(
            1,
            &[message(2, name), vec![0x18, 1], message(13, cues)].concat(),
        )
    };
    let smart_folder = source.0.join("Smart graphics");
    std::fs::create_dir(&smart_folder).unwrap();
    let smart_playlist = [
        message(2, b"2"),
        vec![0x18, 3],
        message(
            14,
            &message(1, &message(1, smart_folder.to_str().unwrap().as_bytes())),
        ),
    ]
    .concat();
    let folder = [
        message(2, b"Media Playlists"),
        vec![0x18, 2],
        message(
            12,
            &[
                playlist(
                    b"Playlist",
                    &playlist_cue(b"Listed cue", b"Media/Assets/listed.png"),
                ),
                playlist(
                    b"Other",
                    &playlist_cue(b"Other cue", b"Media/Assets/other.png"),
                ),
                message(1, &smart_playlist),
            ]
            .concat(),
        ),
    ]
    .concat();
    let root = [vec![0x18, 4], message(12, &message(1, &folder))].concat();
    std::fs::create_dir(source.0.join("Playlists")).unwrap();
    std::fs::write(source.0.join("Playlists/Media"), message(3, &root)).unwrap();
    let fill = [
        message(3, &media_element(b"Media/Assets/theme.png")),
        vec![0x20, 1],
    ]
    .concat();
    let slide = message(1, &message(1, &message(9, &fill)));
    std::fs::create_dir(source.0.join("Themes")).unwrap();
    std::fs::write(
        source.0.join("Themes/Media theme.protheme"),
        message(3, &message(1, &slide)),
    )
    .unwrap();

    let first_cue = b"cue-one";
    let second_cue = b"cue-two";
    let third_cue = b"cue-three";
    let fourth_cue = b"cue-four";
    let verse = [
        message(1, b"571eed42-9b52-4c48-9fd1-879153887992"),
        message(2, b"Verse 8"),
    ]
    .concat();
    let cue_group = [
        message(1, &verse),
        message(2, &message(1, first_cue)),
        message(2, &message(1, second_cue)),
    ]
    .concat();
    let unnamed_group = [
        message(1, &message(1, b"36c56be0-398c-4010-a6ed-786f5bcfceb1")),
        message(2, &message(1, third_cue)),
        message(2, &message(1, fourth_cue)),
    ]
    .concat();
    let named_cues = [
        message(1, &[vec![0x18, 1], message(4, &[8, 22, 24, 1])].concat()),
        message(3, b"Named cues"),
        message(12, &cue_group),
        message(12, &unnamed_group),
        message(
            13,
            &[message(1, first_cue), message(2, b"Slide 1")].concat(),
        ),
        message(
            13,
            &[
                message(1, second_cue),
                message(2, b"Slide 2"),
                message(
                    10,
                    &[vec![0x48, 11], message(3, &message(2, b"Slide 1"))].concat(),
                ),
            ]
            .concat(),
        ),
        message(13, &message(1, third_cue)),
        message(13, &message(1, fourth_cue)),
    ]
    .concat();
    std::fs::write(library.join("Named cues.pro"), named_cues).unwrap();
    let unused_group = [
        message(1, b"625bbbd3-6d76-44ad-84ab-9392fd2a6e5e"),
        message(2, b"42"),
    ]
    .concat();
    std::fs::create_dir_all(source.0.join("Configuration")).unwrap();
    std::fs::write(
        source.0.join("Configuration/Groups"),
        [message(1, &verse), message(1, &unused_group)].concat(),
    )
    .unwrap();
    let unconfigured = [
        message(1, &message(1, b"11111111-2222-4333-8444-555555555555")),
        message(2, b"Unconfigured MIDI"),
        vec![0x18, 1],
    ]
    .concat();
    let configured = [
        message(1, &message(1, b"11111111-2222-4333-8444-666666666666")),
        message(2, b"Loopback device"),
        message(8, &[message(3, b"127.0.0.1"), vec![0x20, 127]].concat()),
    ]
    .concat();
    std::fs::write(
        source.0.join("Configuration/Communications"),
        [message(1, &unconfigured), message(1, &configured)].concat(),
    )
    .unwrap();
    let size = [
        vec![9],
        0.5_f64.to_le_bytes().to_vec(),
        vec![17],
        1_f64.to_le_bytes().to_vec(),
    ]
    .concat();
    let rectangle = [message(1, &[]), message(2, &size)].concat();
    let screen = [
        message(1, b"Partial screen"),
        message(3, &message(1, &message(8, &rectangle))),
        vec![0x48, 1],
    ]
    .concat();
    std::fs::write(source.0.join("Workspace"), message(1, &screen)).unwrap();

    let result = app
        .host
        .invoke(
            "selectProPresenterWorkspace",
            vec![
                json!(source.0),
                json!({"libraries":["Imported"], "categories":["settings","groups","themes","media"]}),
            ],
        )
        .unwrap();
    let workspace = &result["workspace"];
    let media = workspace["media"].as_array().unwrap();
    assert_eq!(media.len(), 2);
    assert_eq!(media[0]["title"], "Listed cue");
    let listed_bin = workspace["mediaLibraries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|bin| bin["title"] == "Playlist")
        .unwrap();
    assert_eq!(media[0]["libraryId"], listed_bin["id"]);
    assert_eq!(media[1]["title"], "Other cue");
    let other_bin = workspace["mediaLibraries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|bin| bin["title"] == "Other")
        .unwrap();
    assert_eq!(media[1]["libraryId"], other_bin["id"]);
    let smart = workspace["mediaLibraries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|bin| bin["title"] == "2")
        .unwrap();
    assert_eq!(smart["type"], "smart");
    assert_eq!(smart["mediaType"], "graphics");
    assert_eq!(smart["parentId"], listed_bin["parentId"]);
    assert_ne!(smart["parentId"], "");
    let theme = workspace["themes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|theme| theme["title"] == "Media theme")
        .unwrap();
    let theme_asset = url::Url::parse(
        theme["slides"][0]["layers"][0]["mediaUrl"]
            .as_str()
            .unwrap(),
    )
    .unwrap()
    .to_file_path()
    .unwrap();
    assert!(theme_asset
        .canonicalize()
        .unwrap()
        .starts_with(app.workspace.0.canonicalize().unwrap()));
    assert_eq!(std::fs::read(theme_asset).unwrap(), image);
    assert_eq!(
        workspace["stats"]["proPresenterVersions"],
        json!(["21.4.2", "22.0.1"])
    );
    let presentations = workspace["library"].as_array().unwrap();
    assert_eq!(presentations.len(), 2);
    let slides = &presentations
        .iter()
        .find(|item| item["title"] == "Named cues")
        .unwrap()["slides"];
    assert_eq!(slides[0]["name"], "Slide 1");
    assert!(slides[0].get("label").is_none());
    assert_eq!(slides[1]["name"], "Slide 2");
    assert_eq!(slides[1]["label"], "Slide 1");
    assert_eq!(slides[0]["groupId"], "verse-8");
    assert!(slides[1].get("groupId").is_none());
    assert_eq!(slides[1]["sectionId"], slides[0]["sectionId"]);
    assert_eq!(slides[2]["groupId"], "no-group");
    assert!(slides[3].get("groupId").is_none());
    assert_eq!(slides[3]["sectionId"], slides[2]["sectionId"]);
    let slides = slides.as_array().unwrap();
    assert_eq!(
        orbit_host::authoring::effective_slide_group_id(slides, 1).as_deref(),
        Some("verse-8")
    );
    assert_eq!(
        orbit_host::authoring::effective_slide_group_id(slides, 3),
        None
    );
    let groups = workspace["groupSettings"].as_object().unwrap();
    assert!(!groups.contains_key("no-group"));
    assert_eq!(groups["verse-8"]["name"], "Verse 8");
    assert_eq!(groups["verse-8"]["key"], "V");
    assert_eq!(groups["42"]["name"], "42");
    for id in [
        "1-1-1",
        "custom-verse",
        "571eed42-9b52-4c48-9fd1-879153887992",
    ] {
        assert!(!groups.contains_key(id), "unexpected group {id}");
    }
    assert_eq!(workspace["screenConfig"]["audience-1"]["enabled"], false);
    let devices = workspace["communicationDevices"].as_array().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0]["title"], "Loopback device");
    let warnings = workspace["importWarnings"].as_array().unwrap();
    assert!(warnings
        .iter()
        .filter_map(Value::as_str)
        .any(
            |warning| warning.contains("Unconfigured MIDI") && warning.contains("was not imported")
        ));
    assert!(!warnings.iter().any(|warning| warning
        .as_str()
        .unwrap()
        .contains("newer than the importer's reference schemas")));
    assert!(warnings.iter().any(|warning| warning
        .as_str()
        .unwrap()
        .contains("partial hardware output target")));
    assert!(warnings.iter().any(|warning| {
        let warning = warning.as_str().unwrap();
        warning.contains("orbit-int12-video.mp4") && warning.contains("is unavailable")
    }));
    assert!(!warnings.iter().any(|warning| {
        let warning = warning.as_str().unwrap();
        warning.contains("orbit-int12-image.png") && warning.contains("is unavailable")
    }));
    assert!(workspace["library"]
        .to_string()
        .contains("ProPresenter Imports"));
}

#[gpui::test]
fn propresenter_import_preserves_masks_and_opens_imported_masks(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, false, |_| {});
    let original = app.snapshot()["masks"][0].clone();
    let transfer = Folder::new();
    let source = transfer.0.join("exported");
    orbit_host::export_pro_presenter_workspace_to(
        &app.workspace.0.join("workspace.sqlite3"),
        &source,
    )
    .unwrap();
    let import = |categories: Value| {
        app.host
            .invoke(
                "selectProPresenterWorkspace",
                vec![
                    json!(source),
                    json!({"libraries":[],"categories":categories}),
                ],
            )
            .unwrap()["workspace"]
            .clone()
    };
    let skipped = import(json!([]));
    assert_eq!(skipped["masks"], json!([original]));
    assert_eq!(skipped["stats"]["importedMaskCount"], 0);
    let workspace = import(json!(["masks"]));
    assert_eq!(workspace["stats"]["importedMaskCount"], 1);
    assert_eq!(workspace["masks"][0], original);
    let mask = &workspace["masks"][1];
    assert_eq!(mask["sourceType"], "propresenter");
    let id = mask["id"].as_str().unwrap();
    assert_eq!(mask["slide"]["id"], format!("{id}-slide"));
    assert!(mask["slide"]["layers"].is_array());
    let database = rusqlite::Connection::open(app.workspace.0.join("workspace.sqlite3")).unwrap();
    assert_eq!(
        database
            .execute(
                "UPDATE workspace_metadata
                 SET payload = json_remove(payload, '$.masks[1].slide.id', '$.masks[1].slide.layers')
                 WHERE id = 1",
                [],
            )
            .unwrap(),
        1,
    );
    drop(database);
    app.restart(cx);
    let commands = cx.update(|cx| app.main.view.read(cx).commands.clone());
    let mut visual = app.visual(cx);
    visual.update(|window, cx| assert!(commands.run("open-mask-canvas", false, window, cx)));
    visual.run_until_parked();
    super::click(&mut visual, &format!("authoring-mask-{id}"));
    assert!(visual
        .debug_bounds("media-transparency-mask-canvas")
        .is_some());
    super::click(&mut visual, "button-theme-shape-tool");
    super::click(&mut visual, "canvas-shape-star");
    assert!(visual
        .debug_bounds("canvas-object-shape-preview-0")
        .is_some());
    app.wait(cx, |app, _| {
        app.snapshot()["masks"][1]["slide"]["layers"][0]["shape"] == "star"
    });
    super::click(&mut visual, "button-theme-text-tool");
    app.wait(cx, |app, _| {
        app.snapshot()["masks"][1]["slide"]["layers"][1]["type"] == "Text"
    });
    assert!(visual.debug_bounds("canvas-object-1").is_some());
    assert!(visual
        .debug_bounds("canvas-object-shape-preview-1")
        .is_none());
}

#[gpui::test]
fn propresenter_import_keeps_unselected_stage_layouts_visible_in_the_editor(
    cx: &mut TestAppContext,
) {
    let mut app = Scenario::new(cx, false, |_| {});
    let existing = app.snapshot()["stageLayouts"].as_array().unwrap().clone();
    assert!(!existing.is_empty());
    let source = Folder::new();
    let library = source.0.join("Libraries/Test Library");
    std::fs::create_dir_all(&library).unwrap();
    std::fs::write(
        library.join("Layered.pro"),
        include_bytes!("../../../../tests/fixtures/propresenter/layered.pro"),
    )
    .unwrap();
    let import = |selection: Value| {
        app.host
            .invoke(
                "selectProPresenterWorkspace",
                vec![json!(source.0), selection],
            )
            .unwrap()["workspace"]
            .clone()
    };
    let without_stage_file =
        import(json!({"libraries":["Test Library"],"categories":["stageLayouts"]}));
    assert_eq!(without_stage_file["stageLayouts"], json!(existing));
    assert_eq!(without_stage_file["stats"]["importedStageLayoutCount"], 0);
    let config = source.0.join("Configuration");
    std::fs::create_dir(&config).unwrap();
    std::fs::write(
        config.join("Stage"),
        include_bytes!("../../../../tests/fixtures/propresenter/object-fill.stage"),
    )
    .unwrap();
    let without_stage_selection = import(json!({"libraries":["Test Library"],"categories":[]}));
    assert_eq!(without_stage_selection["stageLayouts"], json!(existing));
    let stage_id = "7c371df4-cc5d-4c20-8f01-6a298c53ebef";
    let selection = json!({
        "libraries":["Test Library"],
        "categories":["stageLayouts"],
        "items":{"stageLayouts":[stage_id]}
    });
    for _ in 0..2 {
        let imported = import(selection.clone());
        let layouts = imported["stageLayouts"].as_array().unwrap();
        assert_eq!(layouts.len(), existing.len() + 1);
        assert_eq!(layouts[..existing.len()], existing[..]);
        assert_eq!(layouts[existing.len()]["id"], stage_id);
        assert_eq!(
            layouts[existing.len()]["slide"]["id"],
            format!("{stage_id}-slide")
        );
        assert_eq!(imported["stats"]["importedStageLayoutCount"], 1);
    }
    // Older imports kept the embedded slide but did not give it an Orbit editing ID.
    let database = rusqlite::Connection::open(app.workspace.0.join("workspace.sqlite3")).unwrap();
    assert_eq!(
        database
            .execute(
                "UPDATE stage_layouts SET payload = json_remove(payload, '$.slide.id') WHERE id = ?1",
                [stage_id],
            )
            .unwrap(),
        1,
    );
    drop(database);
    app.restart(cx);
    let commands = cx.update(|cx| app.main.view.read(cx).commands.clone());
    let mut visual = app.visual(cx);
    visual.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(3200.)));
    visual.update(|window, cx| assert!(commands.run("open-stage-canvas", false, window, cx)));
    visual.run_until_parked();
    let original = format!("authoring-stage-{}", existing[0]["id"].as_str().unwrap());
    assert!(visual
        .debug_bounds(Box::leak(original.into_boxed_str()))
        .is_some());
    let imported = format!("authoring-stage-{stage_id}");
    super::click(&mut visual, &imported);
    assert!(visual.debug_bounds("canvas-background-enabled").is_some());
}
