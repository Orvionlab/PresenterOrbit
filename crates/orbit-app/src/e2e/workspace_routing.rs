use gpui::TestAppContext;
use orbit_host::Host;
use serde_json::{json, Value};
use std::path::Path;

use super::support::{Folder, Scenario};

fn settings(host: &Host) -> Value {
    host.invoke("getSettings", vec![]).unwrap()
}

fn snapshot(host: &Host, path: &Value) -> Value {
    host.invoke("readWorkspaceSnapshot", vec![path.clone()])
        .unwrap()
}

fn assert_managed_folder(host: &Host, path: &Value) {
    let path_on_disk = Path::new(path.as_str().unwrap());
    let folder = path_on_disk.parent().unwrap();
    let id = uuid::Uuid::parse_str(folder.file_name().unwrap().to_str().unwrap()).unwrap();
    assert_eq!(snapshot(host, path)["workspace"]["id"], id.to_string());
    let root = host.path().app_data_dir().unwrap().join("Workspaces");
    assert_eq!(folder.parent().unwrap(), root.canonicalize().unwrap());
}

fn set_screen(host: &Host, path: &Value, name: &str) {
    host.invoke(
        "mutateScreenConfig",
        vec![
            path.clone(),
            json!({"type":"update","screenId":"audience-1","patch":{
                "targetType":"ndi","ndiName":name,"enabled":true,"label":"Program"
            }}),
            settings(host)["settingsRevision"].clone(),
            snapshot(host, path)["revision"].clone(),
        ],
    )
    .unwrap();
}

#[gpui::test]
fn hardware_outputs_are_shared_by_workspaces_on_the_same_computer(cx: &mut TestAppContext) {
    let app = Scenario::new(cx, false, |_| {});
    let host = &app.host;
    let source = settings(host)["presenterOrbitWorkspacePath"].clone();
    assert_managed_folder(host, &source);
    set_screen(host, &source, "Rehearsal NDI");
    let audio =
        json!({"main":{"enabled":true,"device":"Rehearsal Speakers"},"sdiNdi":{"enabled":false}});
    host.invoke(
        "applyAudioSettings",
        vec![
            audio.clone(),
            settings(host)["settingsRevision"].clone(),
            source.clone(),
        ],
    )
    .unwrap();
    let capture = json!({"id":"microphone","title":"Microphone","behaviorMode":"on","linkedVideoInputIds":[],
        "capture":{"deviceName":"Rehearsal Microphone","channels":[1,2],"levelDb":0,"delayMs":0,"latencyMs":30}});
    host.invoke(
        "saveWorkspaceContent",
        vec![
            source.clone(),
            json!({"audioInputs":[capture]}),
            snapshot(host, &source)["revision"].clone(),
        ],
    )
    .unwrap();
    let active = snapshot(host, &source);
    assert_eq!(
        active["workspace"]["screenConfig"]["audience-1"]["ndiName"],
        "Rehearsal NDI"
    );
    assert_eq!(
        active["workspace"]["audioInputs"][0]["capture"]["deviceName"],
        "Rehearsal Microphone"
    );

    let other = host
        .invoke("createOrbitWorkspace", vec![json!("Other show")])
        .unwrap();
    let other = &other["workspace"]["workspacePath"];
    assert_managed_folder(host, other);
    let renamed = host
        .invoke(
            "renameOrbitWorkspace",
            vec![other.clone(), json!("Rehearsal")],
        )
        .unwrap();
    assert!(renamed["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| {
            entry["path"] == *other && entry["name"] == "Rehearsal" && entry["active"] == true
        }));
    assert_eq!(settings(host)["presenterOrbitWorkspacePath"], *other);
    let unrelated = snapshot(host, other);
    assert_eq!(
        unrelated["workspace"]["screenConfig"]["audience-1"]["ndiName"],
        "Rehearsal NDI"
    );
    assert_eq!(
        settings(host)["audioSettings"]["main"]["device"],
        "Rehearsal Speakers"
    );
    assert_eq!(unrelated["workspace"]["audioInputs"], json!([]));
    assert!(host
        .invoke(
            "applyAudioSettings",
            vec![
                audio,
                settings(host)["settingsRevision"].clone(),
                source.clone()
            ]
        )
        .is_err());
    host.invoke("switchOrbitWorkspace", vec![source.clone()])
        .unwrap();
    assert_eq!(
        settings(host)["audioSettings"]["main"]["device"],
        "Rehearsal Speakers"
    );

    let catalog = host
        .invoke(
            "duplicateOrbitWorkspace",
            vec![source.clone(), json!("Duplicate show")],
        )
        .unwrap();
    let duplicate = &catalog["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "Duplicate show")
        .unwrap()["path"];
    host.invoke("switchOrbitWorkspace", vec![duplicate.clone()])
        .unwrap();
    assert_managed_folder(host, duplicate);
    assert_eq!(
        snapshot(host, duplicate)["workspace"]["screenConfig"]["audience-1"]["ndiName"],
        "Rehearsal NDI"
    );
    set_screen(host, duplicate, "Duplicate NDI");
    host.invoke("switchOrbitWorkspace", vec![source.clone()])
        .unwrap();
    assert_eq!(
        snapshot(host, &source)["workspace"]["screenConfig"]["audience-1"]["ndiName"],
        "Duplicate NDI"
    );

    let copied = Folder::new();
    std::fs::create_dir_all(copied.0.join("Media/Assets")).unwrap();
    std::fs::copy(source.as_str().unwrap(), copied.0.join("workspace.sqlite3")).unwrap();
    let second_computer = Scenario::new(cx, false, |_| {});
    let opened = second_computer
        .host
        .invoke("loadWorkspace", vec![json!(copied.0)])
        .unwrap();
    let path = &opened["workspace"]["workspacePath"];
    let read = snapshot(&second_computer.host, path);
    let screen = &read["workspace"]["screenConfig"]["audience-1"];
    assert_eq!(screen["label"], "Program");
    assert_eq!(screen["enabled"], false);
    assert_ne!(screen["ndiName"], "Duplicate NDI");
    assert!(read["workspace"]["audioInputs"][0].get("capture").is_none());
    assert_eq!(
        settings(&second_computer.host)["audioSettings"]["main"]["enabled"],
        false
    );
}
