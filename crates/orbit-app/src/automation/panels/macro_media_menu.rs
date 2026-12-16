use super::{action_name, command, MacroEditor, Panels};
use crate::automation::runner;
use crate::media::video_loop::{bin_playback, LoopEdit, LoopNumber, BIN_END, LOOP, PLAYBACK, STOP};
use crate::media::{choice_submenu, model::MEDIA_SCALES, reveal_asset};
use crate::state::runtime::Runtime;
use gpui::{prelude::*, Context};
use orbit_ui::{
    controls::{MenuEntry, MenuItem},
    icons::media_layer_icon,
    ActiveTheme,
};
use serde_json::{json, Value};

const BEHAVIOR: [(&str, &str); 2] = [
    ("background", "media.behavior.background"),
    ("foreground", "media.behavior.foreground"),
];
pub(super) fn action_index(entry: &Value, id: &Value) -> Option<usize> {
    entry["actions"]
        .as_array()?
        .iter()
        .position(|action| action["id"] == *id && action["type"] == "media")
}

pub(super) fn entries(
    id: &str,
    action: &Value,
    workspace: &impl orbit_host::WorkspaceRead,
    cx: &Context<Panels>,
) -> Option<[MenuEntry; 2]> {
    let action_id = action["id"].as_str()?.to_owned();
    let t = Runtime::translator(cx);
    let owner = cx.weak_entity();
    let theme = *cx.theme();
    let id = id.to_owned();
    let name = action_name(action, workspace, t);
    let asset = action["targetId"]
        .as_str()
        .and_then(|target| {
            workspace["media"]
                .as_array()?
                .iter()
                .find(|media| runner::source_matches(media, target))
        })
        .unwrap_or(&Value::Null);
    let details = &action["details"];
    let is_visual = matches!(asset["type"].as_str(), Some("image" | "video"));
    let background = details["backgroundBehavior"]
        .as_str()
        .or_else(|| asset["backgroundBehavior"].as_str())
        == Some("background");
    let glyph = || {
        gpui::div()
            .debug_selector(move || {
                if background {
                    "macro-media-background"
                } else {
                    "macro-media-foreground"
                }
                .into()
            })
            .child(media_layer_icon(!background, &theme))
    };
    let remove = || {
        let (id, action_id) = (id.clone(), action_id.clone());
        let item = command(
            &owner,
            t.format("cue.menu.removeAction", &[("name", &name)]),
            move |this, cx| this.remove_macro_action(&id, &action_id, cx),
        );
        if is_visual {
            item.icon_element(glyph())
        } else {
            item
        }
    };
    let request = crate::media::MacroMedia {
        macro_id: id.clone(),
        action: action.clone(),
        asset: asset.clone(),
    };
    let mut entries = vec![
        command(&owner, t.t("media.action.inspector"), move |_, cx| {
            cx.emit(request.clone());
        })
        .disabled(!asset["id"].is_string())
        .into(),
        MenuEntry::Separator,
    ];

    let change = |field: &'static str, value: Value, label: &'static str| {
        let (id, action_id) = (id.clone(), action["id"].clone());
        command(&owner, t.t(label), move |this, cx| {
            this.change_macro(&id, cx, |entry| {
                if let Some(index) = action_index(entry, &action_id) {
                    let details = &mut entry["actions"][index]["details"];
                    if details.is_null() {
                        *details = json!({});
                    }
                    if let Some(details) = details.as_object_mut() {
                        details.insert(field.into(), value.clone());
                    }
                }
            });
        })
    };
    let options = |field: &'static str,
                   label: &'static str,
                   choices: &[(&'static str, &'static str)],
                   current: &str,
                   disabled| {
        choice_submenu(
            t.t(label).into(),
            choices.iter().copied(),
            current,
            disabled,
            |value, label| change(field, json!(value), label),
        )
    };
    if is_visual {
        entries.extend([
            options(
                "backgroundBehavior",
                "media.behavior",
                &BEHAVIOR,
                if background {
                    "background"
                } else {
                    "foreground"
                },
                false,
            ),
            options(
                "backgroundScale",
                "media.scaling",
                &MEDIA_SCALES,
                details["backgroundScale"]
                    .as_str()
                    .or_else(|| asset["backgroundScale"].as_str())
                    .unwrap_or("fit"),
                false,
            ),
        ]);
    }
    if asset["type"] == "video" {
        let playback = bin_playback(details);
        let soft = !details["mediaTransport"]["loopOptions"]["crossfadeSeconds"].is_null();
        let change_loop = |edit: LoopEdit, label| {
            let (id, action_id) = (id.clone(), action["id"].clone());
            command(&owner, t.t(label), move |this, cx| {
                this.change_macro(&id, cx, |entry| {
                    if let Some(index) = action_index(entry, &action_id) {
                        edit.clone().apply(&mut entry["actions"][index]["details"]);
                    }
                });
            })
        };
        let number = |field: LoopNumber, checked: bool| {
            let (id, action_id) = (id.clone(), action["id"].clone());
            command(&owner, t.t(field.title()), move |this, cx| {
                this.macro_editor(
                    &id,
                    MacroEditor::MediaNumber(action_id.clone(), field),
                    None,
                    cx,
                );
                let Some(index) = action_index(&this.form.draft, &action_id) else {
                    return;
                };
                let details = &mut this.form.draft["actions"][index]["details"];
                LoopEdit::for_number(field, details).apply(details);
                this.form.request_focus(&format!(
                    "actions.{index}.details.mediaTransport.loopOptions.{}",
                    field.transport_key()
                ));
            })
            .checked(checked)
            .into()
        };
        let mut playback_entries = PLAYBACK
            .into_iter()
            .map(|(value, label)| {
                change_loop(LoopEdit::Playback(value == LOOP), label)
                    .checked(playback == value)
                    .into()
            })
            .collect::<Vec<_>>();
        playback_entries.extend(
            [LoopNumber::PlayCount, LoopNumber::LoopTime]
                .map(|field| number(field, field.playback() == Some(playback))),
        );
        entries.extend([
            super::submenu(t.t("media.playbackBehavior"), playback_entries),
            MenuEntry::Submenu {
                label: t.t("media.loopBehavior").into(),
                disabled: playback == STOP,
                entries: vec![
                    change_loop(LoopEdit::Standard, "media.loop.standard")
                        .checked(!soft)
                        .into(),
                    number(LoopNumber::SoftLoop, soft),
                ],
            },
            options(
                "backgroundEndBehavior",
                "media.endBehavior",
                &BIN_END,
                details["backgroundEndBehavior"]
                    .as_str()
                    .unwrap_or(BIN_END[0].0),
                playback == LOOP,
            ),
        ]);
    }
    entries.push(MenuEntry::Separator);
    if let Some(path) = asset["sourcePath"].as_str().filter(|path| !path.is_empty()) {
        let path = path.to_owned();
        entries.push(
            command(
                &owner,
                t.t("media.action.openFileLocation"),
                move |this, cx| reveal_asset(&this.runtime, path.clone(), cx),
            )
            .into(),
        );
    }
    entries.push(remove().into());
    let edit = MenuItem::new(t.format("cue.menu.editAction", &[("name", &name)]));
    let item = if is_visual {
        edit.icon_element(glyph())
    } else {
        edit
    };
    Some([
        MenuEntry::SelectableSubmenu { item, entries },
        remove().into(),
    ])
}
