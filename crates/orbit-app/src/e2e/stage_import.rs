use gpui::TestAppContext;
use serde_json::json;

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
    let before = cx.update(|cx| runtime.content.read(cx).workspace.clone());
    // The host refuses a conflict choice it does not know before it reads anything.
    assert!(app
        .host
        .invoke(
            "selectProPresenterWorkspace",
            vec![
                json!(source.0),
                json!({"libraries":[],"categories":["media"],"conflicts":{"libraries":{"Default":"overwrite"}}}),
            ],
        )
        .is_err());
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
    // A media-only import leaves the empty presentation list alone.
    assert_eq!(before["library"], json!([]));
    assert_eq!(imported["workspace"]["library"], before["library"]);
    for key in ["libraries", "playlist"] {
        let kept = imported["workspace"][key].as_array().unwrap();
        for entry in before[key].as_array().unwrap() {
            assert!(
                kept.iter().any(|kept| kept["id"] == entry["id"]),
                "{key} lost {}",
                entry["id"]
            );
        }
    }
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
