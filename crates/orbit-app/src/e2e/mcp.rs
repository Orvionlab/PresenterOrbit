use super::{seed, Scenario};
use base64::{engine::general_purpose::STANDARD, Engine};
use gpui::{AppContext, TestAppContext};
use serde_json::{json, Value};
use std::{
    io::Write,
    net::TcpListener,
    process::{Command, Stdio},
    time::Duration,
};

#[gpui::test]
fn mcp_reads_the_open_workspace_over_the_remote_api(cx: &mut TestAppContext) {
    let mut app = Scenario::new(cx, false, seed);
    let port = TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let settings = app.host.invoke("getSettings", vec![]).unwrap();
    app.host
        .invoke(
            "saveSettings",
            vec![
                json!({"remoteSettings": {
                    "enabled": false,
                    "proPresenterEnabled": false,
                    "mcpEnabled": true,
                    "mcpPort": port,
                    "password": "remote-e2e-password",
                    "mcpPassword": "mcp-e2e-password"
                }}),
                settings["settingsRevision"].clone(),
            ],
        )
        .unwrap();
    let agent = ureq::Agent::config_builder()
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .new_agent();
    let address = format!("http://127.0.0.1:{port}");
    let mcp_status = format!("{address}/api/v1/mcp/status");
    let basic = |password: &str| {
        format!(
            "Basic {}",
            STANDARD.encode(format!("presenter-orbit:{password}"))
        )
    };
    assert!(matches!(
        agent
            .get(&mcp_status)
            .header("Authorization", basic("remote-e2e-password"))
            .call(),
        Err(ureq::Error::StatusCode(401))
    ));
    assert!(matches!(
        agent
            .get(&mcp_status)
            .header("Origin", "https://example.invalid")
            .header("Authorization", basic("mcp-e2e-password"))
            .call(),
        Err(ureq::Error::StatusCode(403))
    ));
    assert!(matches!(
        agent
            .get(format!("{address}/api/v1/status"))
            .header("Authorization", basic("mcp-e2e-password"))
            .call(),
        Err(ureq::Error::StatusCode(404))
    ));
    let metadata = modern_metadata();
    let responses = mcp_requests(
        port,
        [
            json!({"id":"discover","method":"server/discover","params":{"_meta":metadata}}),
            json!({"id":"modern","method":"tools/list","params":{"_meta":metadata}}),
            json!({"id":0,"method":"initialize","params":{
                "protocolVersion":"2025-11-25","capabilities":{},
                "clientInfo":{"name":"orbit-e2e","version":"1"}
            }}),
            json!({"method":"notifications/initialized"}),
            json!({"id":1,"method":"tools/list"}),
            json!({"id":2,"method":"tools/call","params":{"name":"get_live_status"}}),
            json!({"id":3,"method":"tools/call","params":{"name":"list_libraries","arguments":{}}}),
            json!({"id":4,"method":"tools/call","params":{"name":"list_playlists"}}),
            json!({"id":5,"method":"tools/call","params":{"name":"trigger_cue"}}),
            json!({"id":6,"method":"tools/call","params":{"name":"list_libraries","arguments":{"id":"invalid"}}}),
            json!({"id":7,"method":"tools/call","params":{"name":"list_themes"}}),
        ],
    );
    assert_eq!(responses.len(), 10, "{responses:?}");
    assert_eq!(
        responses[0]["result"]["supportedVersions"],
        json!(["2026-07-28"])
    );
    assert_eq!(responses[1]["result"]["resultType"], "complete");
    let responses = &responses[2..];
    assert_eq!(responses[0]["result"]["protocolVersion"], "2025-11-25");
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 10);
    for tool in tools {
        assert_eq!(
            tool["annotations"]["readOnlyHint"],
            !matches!(
                tool["name"].as_str().unwrap(),
                "create_presentation" | "create_playlist" | "delete_playlist" | "orbit_execute"
            )
        );
    }
    let tool_content = |id: usize| -> Value {
        let response = &responses[id];
        assert_eq!(response["id"], id);
        let result = &response["result"];
        assert_ne!(result["isError"], true, "{result}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    assert_eq!(tool_content(2)["workspaceOpen"], true);
    let libraries = tool_content(3);
    let seeded = libraries["libraries"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|library| library["presentations"].as_array().unwrap())
        .find(|item| item["title"] == "Sunday service")
        .unwrap();
    let playlists = tool_content(4);
    let sunday = playlists["playlists"]
        .as_array()
        .unwrap()
        .iter()
        .find(|playlist| playlist["title"] == "Sunday")
        .unwrap();
    assert_eq!(sunday["entries"][0]["presentationId"], seeded["id"]);
    assert_eq!(responses[5]["error"]["code"], -32602);
    assert_eq!(responses[6]["error"]["code"], -32602);

    let themes = tool_content(7);
    let workspace_id = &libraries["workspaceId"];
    assert!(workspace_id.is_string());
    assert_eq!(*workspace_id, themes["workspaceId"]);
    let layout = themes["themes"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|theme| theme["layouts"].as_array().unwrap())
        .next()
        .unwrap();
    let library = libraries["libraries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|library| {
            library["presentations"]
                .as_array()
                .unwrap()
                .contains(seeded)
        })
        .unwrap();
    let arguments = json!({
        "workspaceId":workspace_id,"title":"MCP service","libraryId":library["id"],
        "themeLayoutId":layout["id"],"width":1280,"height":720,"playlistId":sunday["id"],
        "slides":[{"text":"Intro\nSecond line","notes":"First slide note"},{"text":"Close"}],
        "operatorNotes":"Whole presentation note","layer":"announcements",
        "arrangement":{"name":"Alternate","slideOrder":[2,1,2]}
    });
    let call = |name: &str, arguments: Value| {
        mcp_requests(
            port,
            [json!({"id":"create","method":"tools/call","params":{
                "_meta":modern_metadata(),"name":name,"arguments":arguments
            }})],
        )
        .remove(0)["result"]
            .clone()
    };
    let create = |arguments| call("create_presentation", arguments);
    let delete_playlist = |id: &Value| {
        call(
            "delete_playlist",
            json!({"workspaceId":workspace_id,"playlistId":id}),
        )
    };
    assert_eq!(
        call(
            "create_playlist",
            json!({"workspaceId":workspace_id,"title":"MCP playlist"})
        )["isError"],
        true
    );
    assert_eq!(delete_playlist(&sunday["id"])["isError"], true);
    assert_eq!(create(arguments.clone())["isError"], true);

    let set_permissions = |app: &Scenario, read_status, read_catalog, create_presentations| {
        let settings = app.host.invoke("getSettings", vec![]).unwrap();
        let mut remote = settings["remoteSettings"].clone();
        remote["mcpReadStatus"] = json!(read_status);
        remote["mcpReadCatalog"] = json!(read_catalog);
        remote["mcpCreatePresentations"] = json!(create_presentations);
        app.host
            .invoke(
                "saveSettings",
                vec![
                    json!({"remoteSettings": remote}),
                    settings["settingsRevision"].clone(),
                ],
            )
            .unwrap();
    };
    let read = |path| {
        agent
            .get(format!("{address}/api/v1/mcp/{path}"))
            .header("Authorization", basic("mcp-e2e-password"))
            .call()
    };
    set_permissions(&app, false, true, true);
    assert!(matches!(read("status"), Err(ureq::Error::StatusCode(403))));
    assert!(read("libraries").is_ok());
    set_permissions(&app, true, false, true);
    assert!(read("status").is_ok());
    assert!(matches!(
        read("libraries"),
        Err(ureq::Error::StatusCode(403))
    ));
    assert!(matches!(
        read("playlists"),
        Err(ureq::Error::StatusCode(403))
    ));
    assert!(matches!(read("themes"), Err(ureq::Error::StatusCode(403))));

    let mut malformed = arguments.clone();
    malformed["arrangement"]["slideOrder"] = json!([3]);
    assert_eq!(create(malformed)["isError"], true);
    let mut stale = arguments.clone();
    stale["workspaceId"] = json!("different-workspace");
    assert_eq!(create(stale)["isError"], true);
    let created = create(arguments);
    assert_ne!(created["isError"], true, "{created}");
    let created: Value =
        serde_json::from_str(created["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(created["title"], "MCP service");
    let runtime = app.runtime(cx);
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime
                .content
                .read(cx)
                .items
                .get(created["id"].as_str().unwrap())
                .is_some()
        })
    });
    let workspace = app.snapshot();
    let item = workspace["library"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == created["id"])
        .unwrap();
    assert_eq!(item["size"], json!({"width":1280,"height":720}));
    assert_eq!(item["slides"][0]["content"], "Intro\nSecond line");
    assert_eq!(item["slides"][0]["notes"], "First slide note");
    assert_eq!(item["slides"][0]["presentationThemeId"], layout["id"]);
    assert_eq!(item["slides"][1]["width"], 1280);
    assert_eq!(item["operatorNotes"], "Whole presentation note");
    assert_eq!(item["destination"], "announcements");
    assert_eq!(item["selectedArrangementId"], created["arrangementId"]);
    assert_eq!(
        item["arrangements"][0]["sectionIds"],
        json!(["section-2", "section-1", "section-2"])
    );
    let playlist = workspace["playlist"]
        .as_array()
        .unwrap()
        .iter()
        .find(|playlist| playlist["id"] == sunday["id"])
        .unwrap();
    let entry = playlist["items"].as_array().unwrap().last().unwrap();
    assert_eq!(entry["itemId"], created["id"]);
    assert_eq!(entry["arrangementId"], created["arrangementId"]);

    let settings = app.host.invoke("getSettings", vec![]).unwrap();
    let mut remote = settings["remoteSettings"].clone();
    remote["mcpManagePlaylists"] = json!(true);
    remote["mcpReadCatalog"] = json!(true);
    app.host
        .invoke(
            "saveSettings",
            vec![
                json!({"remoteSettings":remote}),
                settings["settingsRevision"].clone(),
            ],
        )
        .unwrap();

    let libraries = call("list_libraries", json!({}));
    let catalog: Value =
        serde_json::from_str(libraries["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(catalog["libraries"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|library| library["presentations"].as_array().unwrap())
        .any(|item| item["id"] == created["id"]
            && item["arrangements"][0]["id"] == created["arrangementId"]));
    let color = format!("{}336699", '#');
    let playlist_args = json!({
        "workspaceId":workspace_id,"title":"MCP playlist","entries":[
            {"type":"header","title":"Opening","color":color},
            {"type":"placeholder","title":"Welcome"},
            {"type":"placeholder","title":"Closing","linkedItemId":created["id"],"arrangementId":created["arrangementId"]},
            {"type":"presentation","itemId":created["id"],"arrangementId":created["arrangementId"],
             "themeLayoutId":layout["id"],"size":{"width":1920,"height":1080}}
        ]
    });
    let mut malformed = playlist_args.clone();
    malformed["entries"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"presentation","itemId":"missing"}));
    assert_eq!(call("create_playlist", malformed)["isError"], true);
    assert_eq!(app.snapshot()["playlist"], workspace["playlist"]);
    assert_eq!(app.snapshot()["library"], workspace["library"]);

    let result = call("create_playlist", playlist_args);
    assert_ne!(result["isError"], true, "{result}");
    let saved: Value =
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    let id = saved["id"].as_str().unwrap();
    assert_eq!(saved["entries"][0]["color"], color);
    assert_eq!(saved["entries"][1]["type"], "placeholder");
    assert!(saved["entries"][1]["linkedItemId"].is_null());
    assert_eq!(saved["entries"][2]["linkedItemId"], created["id"]);
    assert_eq!(
        saved["entries"][2]["arrangementId"],
        created["arrangementId"]
    );
    assert_eq!(saved["entries"][3]["itemId"], created["id"]);
    assert_eq!(
        saved["entries"][3]["arrangementId"],
        created["arrangementId"]
    );
    let updated = app.snapshot();
    let source = updated["library"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == created["id"])
        .unwrap();
    assert_eq!(source["size"], json!({"width":1920,"height":1080}));
    assert_eq!(source["slides"][0]["presentationThemeId"], layout["id"]);

    let runtime = app.runtime(cx);
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime
                .content
                .read(cx)
                .playlists
                .iter()
                .any(|playlist| playlist.id == id)
        })
    });
    cx.update(|cx| {
        runtime.ui.update(cx, |ui, cx| {
            ui.selected_playlist_id = id.to_owned();
            cx.notify();
        })
    });
    let result = delete_playlist(&saved["id"]);
    assert_ne!(result["isError"], true, "{result}");
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime.ui.read(cx).selected_playlist_id.is_empty()
                && runtime
                    .content
                    .read(cx)
                    .playlists
                    .iter()
                    .all(|playlist| playlist.id != id)
        })
    });
    assert_eq!(app.snapshot()["library"], updated["library"]);
    assert_eq!(app.snapshot()["playlist"], workspace["playlist"]);
    assert_eq!(delete_playlist(&saved["id"])["isError"], true);

    indexed_workspace(&mut app, &call, cx);
    indexed_outputs(&mut app, &call, cx);
    indexed_show(&mut app, &call, cx);

    let runtime = app.runtime(cx);
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            crate::settings::persist::shown(&runtime, cx)["remoteSettings"]["mcpPort"] == port
        })
    });
    let window = cx.add_window(move |window, cx| {
        let view = cx.new(|cx| crate::settings::SettingsView::new(runtime, cx));
        view.update(cx, |view, cx| view.select("mcp", cx));
        orbit_ui::controls::Root::new(view, window, cx)
    });
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    for field in ["mcp-password-field", "mcp-port-field"] {
        assert!(visual.debug_bounds(field).unwrap().size.width >= gpui::px(100.));
    }
    let mut copy = |button| {
        super::click(&mut visual, button);
        let contents = visual.read_from_clipboard().unwrap().text().unwrap();
        assert!(!contents.contains("mcp-e2e-password"));
        contents
    };
    let claude = copy("button-mcp-copy-claude");
    assert_eq!(claude.lines().count(), 1);
    assert!(
        claude.starts_with("claude mcp add --transport stdio --scope user presenter_orbit --env ")
    );
    assert!(claude.contains("Read-Host -MaskInput"));
    assert!(claude.contains(&format!("'PRESENTER_ORBIT_MCP_PORT={port}' -- ")));
    assert!(claude.ends_with("' --mcp"));
    let codex = copy("button-mcp-copy-codex");
    assert_eq!(codex.lines().count(), 1);
    assert!(codex.starts_with("codex mcp add presenter_orbit "));
    assert!(codex.contains("Read-Host -MaskInput"));
    assert!(codex.contains(&format!("--env 'PRESENTER_ORBIT_MCP_PORT={port}'")));
    assert!(codex.ends_with("' --mcp"));
}

fn indexed_workspace(
    app: &mut Scenario,
    call: &impl Fn(&str, Value) -> Value,
    cx: &mut TestAppContext,
) {
    let content = |result: Value| -> Value {
        assert_ne!(result["isError"], true, "{result}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let index = content(call("orbit_index", json!({"action":"theme.layout.save"})));
    assert_eq!(index["tool"], "orbit_execute");
    assert_eq!(
        index["inputSchema"]["properties"]["layout"]["type"],
        "object"
    );
    let read = |action, parameters| {
        content(call(
            "orbit_read",
            json!({"action":action,"parameters":parameters}),
        ))
    };
    let themes = read("theme.list", json!({"limit":1}));
    assert_eq!(themes["items"].as_array().unwrap().len(), 1);
    assert!(themes["items"][0].get("slides").is_none());
    let exec = |action, mut parameters: Value| {
        parameters["workspaceId"] = themes["workspaceId"].clone();
        call(
            "orbit_execute",
            json!({"action":action,"parameters":parameters}),
        )
    };
    let layout = json!({"id":"main","name":"Main","width":1280,"height":720,"layers":[]});
    let create_theme =
        json!({"revision":themes["revision"],"patch":{"title":"MCP theme","slides":[layout]}});
    assert_eq!(exec("theme.save", create_theme.clone())["isError"], true);
    assert_eq!(exec("message.clear", json!({}))["isError"], true);

    let settings = app.host.invoke("getSettings", vec![]).unwrap();
    let mut remote = settings["remoteSettings"].clone();
    remote["mcpEditContent"] = json!(true);
    remote["mcpControlLive"] = json!(true);
    app.host
        .invoke(
            "saveSettings",
            vec![
                json!({"remoteSettings":remote}),
                settings["settingsRevision"].clone(),
            ],
        )
        .unwrap();

    let theme = content(exec("theme.save", create_theme.clone()));
    assert_eq!(exec("theme.save", create_theme)["isError"], true);
    let changed = content(exec(
        "theme.layout.save",
        json!({
            "revision":theme["revision"], "id":theme["id"], "layoutId":"main",
            "layout":{"name":"Updated","width":1920,"height":1080,"layers":[]}
        }),
    ));
    assert_eq!(
        read("theme.layout", json!({"id":theme["id"],"layoutId":"main"}))["item"]["width"],
        1920
    );
    let runtime = app.runtime(cx);
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime.content.read(cx).workspace["themes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value["id"] == theme["id"] && value["slides"][0]["name"] == "Updated")
        })
    });

    let prop = content(exec(
        "prop.edit",
        json!({
            "revision":changed["revision"],"mutation":{"type":"create","baseTitle":"MCP prop"}
        }),
    ));
    let message = content(exec(
        "message.save",
        json!({
            "revision":prop["revision"],"patch":{"title":"MCP message","text":"Welcome","themeId":theme["id"],"themeSlideId":"main"}
        }),
    ));
    let macro_patch = json!({"title":"MCP macro","actions":[{
        "id":"show-prop","type":"prop","targetId":prop["createdPropId"],"value":"show"
    }]});
    let saved_macro = content(exec(
        "macro.save",
        json!({"revision":message["revision"],"patch":macro_patch}),
    ));
    let macro_item = read("macro.get", json!({"id":saved_macro["id"]}));
    assert_eq!(
        macro_item["item"]["actions"][0]["targetId"],
        prop["createdPropId"]
    );
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime.content.read(cx).workspace["macros"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value["id"] == saved_macro["id"])
        })
    });
    assert_eq!(exec("macro.run", json!({"id":"missing"}))["isError"], true);
    let running = content(exec("macro.run", json!({"id":saved_macro["id"]})));
    app.wait(cx, |_, _| {
        read("live.result", json!({"requestId":running["requestId"]}))["status"] == "completed"
    });
    let queued = content(exec("message.show", json!({"id":message["id"]})));
    assert_eq!(queued["status"], "queued");
    app.wait(cx, |_, _| {
        read("live.result", json!({"requestId":queued["requestId"]}))["status"] == "dispatched"
    });
    let clear = content(exec("message.clear", json!({})));
    app.wait(cx, |_, _| {
        read("live.result", json!({"requestId":clear["requestId"]}))["status"] == "dispatched"
    });

    let audio = content(exec(
        "media_library.edit",
        json!({
            "revision":saved_macro["revision"],"mutation":{"type":"create","baseTitle":"MCP audio","libraryType":"playlist","mediaType":"audio"}
        }),
    ));
    assert_eq!(
        read(
            "media_library.get",
            json!({"id":audio["selectedMediaLibraryId"]})
        )["item"]["mediaType"],
        "audio"
    );
    assert_eq!(
        exec(
            "media.import",
            json!({
                "revision":audio["revision"],"libraryId":audio["selectedMediaLibraryId"],"path":"relative.wav"
            })
        )["isError"],
        true
    );
    let files = super::support::Folder::new();
    let local_audio = files.0.join("MCP track.wav");
    super::audio_fixture(&local_audio, 330.);
    let imported = content(exec(
        "media.import",
        json!({
            "revision":audio["revision"],"libraryId":audio["selectedMediaLibraryId"],"path":local_audio
        }),
    ));
    let track = read("media.get", json!({"id":imported["id"]}));
    assert_eq!(track["item"]["title"], "MCP track");
    assert_eq!(track["item"]["type"], "audio");
    let removed = content(exec(
        "media.delete",
        json!({
            "revision":imported["revision"],"id":imported["id"]
        }),
    ));
    let deleted = content(exec(
        "macro.delete",
        json!({"revision":removed["revision"],"id":saved_macro["id"]}),
    ));
    let deleted = content(exec(
        "message.delete",
        json!({"revision":deleted["revision"],"id":message["id"]}),
    ));
    let deleted = content(exec(
        "prop.edit",
        json!({"revision":deleted["revision"],"mutation":{"type":"delete","propId":prop["createdPropId"]}}),
    ));
    content(exec(
        "theme.delete",
        json!({"revision":deleted["revision"],"id":theme["id"]}),
    ));
    assert_eq!(read("theme.list", json!({"query":"MCP theme"}))["total"], 0);
}

fn indexed_outputs(
    app: &mut Scenario,
    call: &impl Fn(&str, Value) -> Value,
    cx: &mut TestAppContext,
) {
    let content = |result: Value| -> Value {
        assert_ne!(result["isError"], true, "{result}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let read = |action, parameters| {
        content(call(
            "orbit_read",
            json!({"action":action,"parameters":parameters}),
        ))
    };
    let screens = read("screen.list", json!({}));
    let screen = screens["screens"]
        .as_object()
        .unwrap()
        .iter()
        .find(|(_, value)| value["type"] == "audience")
        .unwrap()
        .0;
    let exec = |action, mut parameters: Value| {
        parameters["workspaceId"] = screens["workspaceId"].clone();
        call(
            "orbit_execute",
            json!({"action":action,"parameters":parameters}),
        )
    };
    let output_audio = read("audio_output.get", json!({}));
    let mut gain = json!({"settingsRevision":output_audio["settingsRevision"],"section":"inspector","patch":{"level":-12}});
    assert_eq!(exec("audio_output.save", gain.clone())["isError"], true);
    let settings = app.host.invoke("getSettings", vec![]).unwrap();
    let mut remote = settings["remoteSettings"].clone();
    remote["mcpConfigureOutputs"] = json!(true);
    app.host
        .invoke(
            "saveSettings",
            vec![
                json!({"remoteSettings":remote}),
                settings["settingsRevision"].clone(),
            ],
        )
        .unwrap();
    assert_eq!(exec("audio_output.save", gain.clone())["isError"], true);
    let output_audio = read("audio_output.get", json!({}));
    gain["settingsRevision"] = output_audio["settingsRevision"].clone();
    assert_eq!(
        content(exec("audio_output.save", gain))["audioSettings"]["inspector"]["level"].as_f64(),
        Some(-12.0)
    );

    let screens_now = read("screen.list", json!({}));
    let result = content(exec(
        "screen.edit",
        json!({
            "revision":screens_now["revision"],"settingsRevision":screens_now["settingsRevision"],
            "mutation":{"type":"setLookLayer","screenId":screen,"layerId":"props","enabled":false}
        }),
    ));
    assert_eq!(result["screenConfig"][screen]["lookLayers"]["props"], false);
    let screens_now = read("screen.list", json!({}));
    let look = content(exec(
        "look.save",
        json!({
            "revision":screens_now["revision"],"patch":{"title":"MCP look","transitionSeconds":0.0,"screenLooks":[{"screenId":screen,"lookLayers":{"props":true,"videoInput":false}}]}
        }),
    ));
    let video = content(exec(
        "video_input.save",
        json!({
            "revision":look["revision"],"patch":{"title":"Test camera","scale":"fit"}
        }),
    ));
    assert_eq!(
        exec("video_input.show", json!({"id":video["id"]}))["isError"],
        true
    );
    let video = content(exec(
        "video_input.save",
        json!({
            "revision":video["revision"],"id":video["id"],
            "patch":{"cameraSource":{"deviceName":"Unopened test camera","width":640,"height":480,"fps":30}}
        }),
    ));
    let audio = content(exec(
        "audio_input.save",
        json!({
            "revision":video["revision"],"patch":{"title":"Test audio","behaviorMode":"off",
            "capture":{"deviceName":"Unopened test device","channels":[1,1],"levelDb":0,"delayMs":0,"latencyMs":50},
            "linkedVideoInputIds":[video["id"]]}
        }),
    ));
    let runtime = app.runtime(cx);
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime.content.read(cx).workspace["audioInputs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["id"] == audio["id"])
                && runtime.content.read(cx).workspace["audienceLooks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["id"] == look["id"])
        })
    });
    let live_look = content(exec("look.activate", json!({"id":look["id"]})));
    app.wait(cx, |_, _| {
        read("live.result", json!({"requestId":live_look["requestId"]}))["status"] == "applied"
    });
    app.wait(cx, |_, _| {
        read("screen.list", json!({}))["screens"][screen]["lookLayers"]["props"] == true
    });
    let live_video = content(exec("video_input.show", json!({"id":video["id"]})));
    app.wait(cx, |_, _| {
        read("live.result", json!({"requestId":live_video["requestId"]}))["status"] == "dispatched"
    });
    app.wait(cx, |_, cx| {
        cx.update(|cx| runtime.output.read(cx).live["liveVideoInputId"] == video["id"])
    });
    let cleared = content(exec("video_input.clear", json!({})));
    app.wait(cx, |_, _| {
        read("live.result", json!({"requestId":cleared["requestId"]}))["status"] == "dispatched"
    });
    assert_eq!(
        exec("audio_input.control", json!({"id":audio["id"],"levelDb":8}))["isError"],
        true
    );
    let live_audio = content(exec(
        "audio_input.control",
        json!({"id":audio["id"],"levelDb":-15}),
    ));
    app.wait(cx, |_, _| {
        read("live.result", json!({"requestId":live_audio["requestId"]}))["status"] == "dispatched"
    });
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime
                .output
                .read(cx)
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| {
                    snapshot["audioInputs"].as_array().is_some_and(|inputs| {
                        inputs.iter().any(|input| {
                            input["id"] == audio["id"]
                                && input["capture"]["levelDb"].as_f64() == Some(-15.0)
                        })
                    })
                })
        })
    });
    assert_eq!(
        read("audio_input.get", json!({"id":audio["id"]}))["item"]["capture"]["levelDb"],
        0
    );
    let current = read("video_input.get", json!({"id":video["id"]}));
    content(exec(
        "video_input.delete",
        json!({"id":video["id"],"revision":current["revision"]}),
    ));
    assert_eq!(
        read("audio_input.get", json!({"id":audio["id"]}))["item"]["linkedVideoInputIds"],
        json!([])
    );
}

fn indexed_show(app: &mut Scenario, call: &impl Fn(&str, Value) -> Value, cx: &mut TestAppContext) {
    let content = |result: Value| -> Value {
        assert_ne!(result["isError"], true, "{result}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let read = |action, parameters| {
        content(call(
            "orbit_read",
            json!({"action":action,"parameters":parameters}),
        ))
    };
    let catalog = read("playlist.list", json!({"query":"Sunday"}));
    let playlist_id = &catalog["items"][0]["id"];
    let exec = |action, mut parameters: Value| {
        parameters["workspaceId"] = catalog["workspaceId"].clone();
        call(
            "orbit_execute",
            json!({"action":action,"parameters":parameters}),
        )
    };
    let playlist = read("playlist.get", json!({"id":playlist_id}));
    let entry = &playlist["item"]["items"][0];
    let item_id = &entry["itemId"];
    let cues = read(
        "playlist.cues",
        json!({"playlistId":playlist_id,"playlistEntryId":entry["id"],"limit":1}),
    );
    assert_eq!(cues["total"], 2);
    assert_eq!(cues["nextOffset"], 1);
    let first = &cues["items"][0];
    let edit = content(exec(
        "presentation.edit",
        json!({
            "revision":cues["revision"],"id":item_id,"operation":{"type":"setSlideNotes","slideId":first["id"],"notes":"Keep the first cue up."}
        }),
    ));
    let added = content(exec(
        "playlist.edit",
        json!({
            "revision":edit["revision"],"mutation":{"type":"createEntry","playlistId":playlist_id,"entryType":"placeholder","title":"MCP linked cue"}
        }),
    ));
    let placeholder = &added["createdEntryIds"][0];
    assert_eq!(
        exec(
            "playlist.edit",
            json!({
                "revision":added["revision"],"mutation":{"type":"setPlaceholderLink","playlistId":playlist_id,"entryId":placeholder,"linkedItemId":"missing"}
            })
        )["isError"],
        true
    );
    let linked = content(exec(
        "playlist.edit",
        json!({
            "revision":added["revision"],"mutation":{"type":"setPlaceholderLink","playlistId":playlist_id,"entryId":placeholder,"linkedItemId":item_id}
        }),
    ));
    let cues = read(
        "playlist.cues",
        json!({"playlistId":playlist_id,"playlistEntryId":placeholder}),
    );
    assert_eq!(cues["items"][0]["notes"], "Keep the first cue up.");
    let mut take = cues["target"].clone();
    take["slideId"] = cues["items"][0]["id"].clone();
    if let Some(instance) = cues["items"][0]["cueInstanceId"].as_str() {
        take["cueInstanceId"] = json!(instance);
    }
    assert_eq!(content(exec("cue.take", take))["status"], "applied");
    assert_eq!(content(exec("cue.next", json!({})))["status"], "applied");

    content(exec(
        "stage_message.control",
        json!({"mode":"edit","text":"Two minutes"}),
    ));
    content(exec("stage_message.control", json!({"mode":"show"})));
    let status = read("stage_message.status", json!({}));
    assert_eq!(
        status["message"],
        json!({"text":"Two minutes","state":"visible"})
    );
    content(exec("stage_message.control", json!({"mode":"clear"})));
    let timer = content(exec(
        "timer.edit",
        json!({
            "revision":linked["revision"],"mutation":{"type":"create","baseName":"MCP countdown","patch":{"durationSeconds":45}}
        }),
    ));
    let timer_id = timer["createdTimerId"].as_str().unwrap();
    let runtime = app.runtime(cx);
    app.wait(cx, |_, cx| {
        cx.update(|cx| {
            runtime
                .output
                .read(cx)
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| {
                    snapshot["countdownTimers"]
                        .as_array()
                        .is_some_and(|timers| timers.iter().any(|entry| entry["id"] == timer_id))
                })
        })
    });
    assert_eq!(
        content(exec("timer.control", json!({"id":timer_id,"mode":"start"})))["status"],
        "applied"
    );
    assert!(read("timer.status", json!({}))["serverTimeMs"].is_i64());
    content(exec(
        "timer.control",
        json!({"id":timer_id,"mode":"increment","seconds":-5}),
    ));
    content(exec("timer.control", json!({"id":timer_id,"mode":"stop"})));

    let libraries = content(call("list_libraries", json!({})));
    let library = libraries["libraries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|library| {
            library["presentations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["id"] == *item_id)
        })
        .unwrap();
    let timeline = content(exec(
        "presentation.edit",
        json!({
            "revision":timer["revision"],"id":item_id,"operation":{"type":"setTimeline","timeline":{
                "durationSeconds":30,"loop":false,"cues":[{"id":"second","timeSeconds":5,"cueId":cues["items"][1]["id"]}]
            }}
        }),
    ));
    let expected = read("timeline.status", json!({}));
    let seek = json!({"mode":"seek","seconds":6,"presentationId":item_id,"libraryId":library["id"],"expected":expected["expected"]});
    let position = content(exec("timeline.control", seek.clone()));
    assert_eq!(
        position["patch"]["timelineTransport"]["positionSeconds"].as_f64(),
        Some(6.0)
    );
    assert_eq!(position["patch"]["liveSlideId"], cues["items"][1]["id"]);
    assert_eq!(exec("timeline.control", seek)["isError"], true);

    let settings = app.host.invoke("getSettings", vec![]).unwrap();
    app.host.invoke("saveTickers", vec![settings["presenterOrbitWorkspacePath"].clone(), json!([{
        "id":"mcp-ticker","title":"MCP ticker","text":"Welcome","speed":20,"direction":"left","repeat":true
    }]), timeline["revision"].clone()]).unwrap();
    let ticker = content(exec(
        "ticker.control",
        json!({"mode":"play","id":"mcp-ticker"}),
    ));
    let ticker_state = read("ticker.status", json!({}));
    assert_eq!(
        ticker["ticker"]["generation"],
        ticker_state["ticker"]["generation"]
    );
    content(exec(
        "ticker.control",
        json!({"mode":"seek","seconds":4,"generation":ticker_state["ticker"]["generation"]}),
    ));
    content(exec(
        "ticker.control",
        json!({"mode":"clear","generation":ticker_state["ticker"]["generation"]}),
    ));
    assert_eq!(
        read("recording.status", json!({}))["captureStatus"]["active"],
        false
    );
    assert_eq!(
        exec("recording.start", json!({"id":"missing-preset"}))["isError"],
        true
    );
}

fn modern_metadata() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
    })
}

fn mcp_requests(port: u16, requests: impl IntoIterator<Item = Value>) -> Vec<Value> {
    let executable = std::env::var_os("PRESENTER_ORBIT_E2E_EXECUTABLE").unwrap();
    let mut child = Command::new(&executable)
        .arg("--mcp")
        .env("PRESENTER_ORBIT_MCP_PORT", port.to_string())
        .env("PRESENTER_ORBIT_MCP_PASSWORD", "mcp-e2e-password")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut input = child.stdin.take().unwrap();
        for request in requests {
            let mut request = request;
            request["jsonrpc"] = json!("2.0");
            writeln!(input, "{request}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
