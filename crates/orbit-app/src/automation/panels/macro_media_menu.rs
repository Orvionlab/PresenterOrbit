use super::{action_name, command, MacroEditor, Panels};
use crate::automation::runner;
use crate::media::video_loop::{LoopNumber, END, LOOP, PLAYBACK, STOP};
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
    workspace: &Value,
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
    let (inspect_id, inspect_action) = (id.clone(), action["id"].clone());
    let mut entries = vec![
        command(&owner, t.t("media.action.inspector"), move |this, cx| {
            this.macro_editor(
                &inspect_id,
                MacroEditor::Action(inspect_action.clone(), None),
                None,
                cx,
            );
        })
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
        let playback = details["playback"]
            .as_str()
            .filter(|value| !value.is_empty())
            .unwrap_or(PLAYBACK[0].0);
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
                let path = format!("actions.{index}.details");
                if let Some(playback) = field.playback() {
                    this.form.set(&format!("{path}.playback"), json!(playback));
                } else {
                    this.form.set(&format!("{path}.softLoop"), json!(true));
                }
                let setting = format!("{path}.{}", field.key());
                if !super::super::super::form::get(&this.form.draft, &setting)
                    .as_f64()
                    .is_some_and(|value| value > 0.)
                {
                    this.form.set(&setting, field.initial());
                }
                this.form.request_focus(&setting);
            })
            .checked(checked)
            .into()
        };
        let mut playback_entries = PLAYBACK
            .into_iter()
            .map(|(value, label)| {
                change("playback", json!(value), label)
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
                    change("softLoop", json!(false), "media.loop.standard")
                        .checked(details["softLoop"] != true)
                        .into(),
                    number(LoopNumber::SoftLoop, details["softLoop"] == true),
                ],
            },
            options(
                "endBehavior",
                "media.endBehavior",
                &END,
                details["endBehavior"].as_str().unwrap_or(END[0].0),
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
