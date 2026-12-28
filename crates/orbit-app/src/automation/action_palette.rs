use gpui::{div, prelude::*, Context, Window};
use orbit_ui::controls::{ActionButton, ButtonVariant, IconButton, PanelHeader};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::{
    action_list,
    form::{Kind, Spec},
};

#[derive(Clone)]
pub enum Target {
    Slide(String, String),
    Macro(String),
}

pub enum Request {
    Open(Target),
    Apply(Target, Drag),
}

#[derive(Clone, Copy)]
pub enum Media {
    Visual,
    Audio,
    Playlist,
}

#[derive(Clone, Copy)]
pub enum Choice {
    Clear(&'static str),
    Action(&'static str),
    Media(Media),
}

impl Choice {
    pub fn draft(self) -> Value {
        let kind = match self {
            Self::Clear(_) => "clear",
            Self::Action(kind) => kind,
            Self::Media(_) => "media",
        };
        let mut action = json!({
            "id": uuid::Uuid::new_v4().to_string(), "type": kind, "enabled": true, "delaySeconds": 0
        });
        if let Self::Clear(layer) = self {
            action["targetLayer"] = json!(layer);
        }
        if kind == "capture" {
            action["details"] = json!({"start":{"presetIdentification":""}});
        }
        action
    }

    pub fn specs(
        self,
        path: &str,
        action: &Value,
        workspace: &impl orbit_host::WorkspaceRead,
        excluded: &str,
        t: Translator,
    ) -> Vec<Spec> {
        let mut specs = action_list::specs(path, action, workspace, excluded, t);
        specs.retain(|spec| spec.path != format!("{path}.type"));
        if let Self::Media(kind) = self {
            if let Some(spec) = specs
                .iter_mut()
                .find(|spec| spec.path == format!("{path}.targetId"))
            {
                let mut options = vec![(String::new(), t.t("automation.macros.chooseTarget"))];
                options.extend(media_options(workspace, kind));
                spec.kind = Kind::Choice(options);
            }
        }
        specs
    }
}

fn media_options(workspace: &impl orbit_host::WorkspaceRead, kind: Media) -> Vec<(String, String)> {
    let assets = workspace["media"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let label = |entry: &Value, prefix: &str| {
        let id = entry["id"].as_str()?;
        let title = entry["title"].as_str().unwrap_or(id);
        Some((id.to_owned(), format!("{prefix}{title}")))
    };
    if matches!(kind, Media::Playlist) {
        let libraries = workspace["mediaLibraries"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        return libraries
            .iter()
            .filter(|entry| entry["type"] == "playlist" && entry["mediaType"] == "graphics")
            .filter_map(|library| Some((library["id"].as_str()?, library["title"].as_str()?)))
            .flat_map(|(id, title)| {
                let prefix = format!("{title} / ");
                crate::media::model::selection(assets, libraries, false, id)
                    .into_iter()
                    .filter_map(move |asset| label(asset, &prefix))
            })
            .filter(|(id, _)| seen.insert(id.clone()))
            .collect();
    }
    assets
        .iter()
        .filter(|asset| match kind {
            Media::Visual => matches!(asset["type"].as_str(), Some("image" | "video")),
            Media::Audio => asset["type"] == "audio",
            Media::Playlist => false,
        })
        .filter_map(|asset| label(asset, ""))
        .collect()
}

#[derive(Clone)]
pub struct Drag {
    pub choice: Choice,
    pub workspace: String,
}

struct DragPreview(String);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .px(theme.metrics.space_sm)
            .py(theme.metrics.space_xs)
            .bg(theme.colors.popover_bg)
            .text_color(theme.colors.text)
            .text_size(theme.metrics.font_sm)
            .child(self.0.clone())
    }
}

type Tile = (&'static str, &'static str, &'static str, Choice);

const GROUPS: &[(&str, &[Tile])] = &[
    (
        "automation.palette.clear",
        &[
            (
                "clear-group",
                "media.markerAction.clear-group",
                "circle-x",
                Choice::Action("clear-group"),
            ),
            (
                "clear-audio",
                "presentation.command.clearAudio",
                "music",
                Choice::Clear("audio"),
            ),
            (
                "clear-media",
                "presentation.command.clearMedia",
                "media-layer-photo",
                Choice::Clear("background"),
            ),
            (
                "clear-video-input",
                "automation.palette.clearVideoInput",
                "video",
                Choice::Clear("video-input"),
            ),
            (
                "clear-props",
                "presentation.command.clearProps",
                "stack-front",
                Choice::Clear("prop"),
            ),
            (
                "clear-messages",
                "presentation.command.clearMessages",
                "send",
                Choice::Clear("messages"),
            ),
            (
                "clear-announcements",
                "presentation.command.clearAnnouncements",
                "speakerphone",
                Choice::Clear("announcements"),
            ),
            (
                "clear-slide",
                "presentation.command.clearSlide",
                "polaroid",
                Choice::Clear("slide"),
            ),
        ],
    ),
    (
        "automation.palette.media",
        &[
            (
                "media",
                "media.graphics",
                "media-layer-photo",
                Choice::Media(Media::Visual),
            ),
            ("audio", "media.audio", "music", Choice::Media(Media::Audio)),
            (
                "media-playlist",
                "automation.macros.mediaPlaylist",
                "list",
                Choice::Media(Media::Playlist),
            ),
            (
                "audio-playlist",
                "automation.macros.audioPlaylist",
                "list",
                Choice::Action("audio-playlist"),
            ),
            (
                "video-input",
                "automation.macros.addActionCategory.video-input",
                "video",
                Choice::Action("video-input"),
            ),
            (
                "audio-input",
                "automation.macros.addActionCategory.audio-input",
                "audio-waveform",
                Choice::Action("audio-input"),
            ),
        ],
    ),
    (
        "automation.palette.interactive",
        &[
            (
                "stage",
                "automation.macros.addActionCategory.stage",
                "microphone",
                Choice::Action("stage"),
            ),
            (
                "slide-destination",
                "automation.macros.slideDestination",
                "arrows-exchange",
                Choice::Action("slide-destination"),
            ),
            (
                "timer",
                "automation.macros.addActionCategory.timer",
                "clock",
                Choice::Action("timer"),
            ),
            (
                "prop",
                "automation.macros.addActionCategory.prop",
                "stack-front",
                Choice::Action("prop"),
            ),
            (
                "audience-look",
                "automation.macros.addActionCategory.audience-look",
                "eye",
                Choice::Action("audience-look"),
            ),
            (
                "message",
                "automation.macros.addActionCategory.message",
                "send",
                Choice::Action("message"),
            ),
            (
                "macro",
                "automation.macros.addActionCategory.macro",
                "square-letter-m",
                Choice::Action("macro"),
            ),
            (
                "capture",
                "automation.macros.addActionCategory.capture",
                "circle",
                Choice::Action("capture"),
            ),
        ],
    ),
];

/// The layers a clear action clears: the layer, its label and its icon.
pub fn clear_layers() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    GROUPS
        .iter()
        .flat_map(|(_, tiles)| tiles.iter())
        .filter_map(|&(_, label, icon, choice)| match choice {
            Choice::Clear(layer) => Some((layer, label, icon)),
            _ => None,
        })
}

/// The icon of an action type in menus.
pub fn icon(kind: &str) -> &'static str {
    GROUPS
        .iter()
        .flat_map(|(_, tiles)| tiles.iter())
        .find(|(id, ..)| *id == kind)
        .map_or(
            match kind {
                "clear" => "circle-x",
                "presentation" => "polaroid",
                "playlist" => "list",
                _ => "player-play",
            },
            |(_, _, icon, _)| icon,
        )
}

pub fn render<T: 'static>(
    workspace: &str,
    window: &Window,
    cx: &Context<T>,
    apply: fn(&mut T, Drag, &mut Context<T>),
    close: fn(&mut T, &mut Context<T>),
) -> gpui::Stateful<gpui::Div> {
    let theme = *cx.theme();
    let metrics = theme.metrics;
    let t = *cx.global::<Translator>();
    let title = t.t("automation.palette.title");
    let viewport = window.viewport_size();
    div()
        .id("action-palette")
        .debug_selector(|| "action-palette".into())
        .absolute()
        .left(metrics.space_sm)
        .bottom(metrics.header_height + metrics.space_sm)
        .w((viewport.width / 2.).min(metrics.space_lg * 36.))
        .max_h(viewport.height / 2.)
        .occlude()
        .flex()
        .flex_col()
        .border_1()
        .border_color(theme.colors.border)
        .bg(theme.colors.popover_bg)
        .child(
            PanelHeader::new(title).prominent().action(
                IconButton::new("close-action-palette", "x", t.t("common.close"))
                    .on_click(cx.listener(move |view, _, _, cx| close(view, cx))),
            ),
        )
        .child(
            div()
                .id("action-palette-scroll")
                .min_h_0()
                .overflow_y_scroll()
                .p(metrics.space_sm)
                .flex()
                .flex_col()
                .gap(metrics.space_sm)
                .children(GROUPS.iter().map(|(heading, tiles)| {
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .child(
                            div()
                                .text_size(metrics.font_sm)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(t.t(heading)),
                        )
                        .child(div().flex().flex_wrap().gap(metrics.space_2xs).children(
                            tiles.iter().map(|&(id, key, icon, choice)| {
                                let label = t.t(key);
                                let drag = Drag {
                                    choice,
                                    workspace: workspace.to_owned(),
                                };
                                let picked = drag.clone();
                                div()
                                    .id(gpui::SharedString::from(format!(
                                        "action-palette-tile-{id}"
                                    )))
                                    .on_drag(drag, {
                                        let label = label.clone();
                                        move |_, _, _, cx| cx.new(|_| DragPreview(label.clone()))
                                    })
                                    .child(
                                        ActionButton::new(format!("action-palette-{id}"), label)
                                            .variant(ButtonVariant::Ghost)
                                            .compact()
                                            .icon(icon)
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                apply(view, picked.clone(), cx)
                                            })),
                                    )
                            }),
                        ))
                })),
        )
}
