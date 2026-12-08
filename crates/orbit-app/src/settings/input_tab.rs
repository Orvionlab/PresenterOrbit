//! `InputsSettingsPanelBridge.tsx`, `AudioInputsPanelBridge.tsx`, `AudioInputFields.tsx`, `InputList.tsx`, and
//! `NdiDiscoveryPage.tsx`: the Inputs tab, with video and audio inputs behind a toggle, and the NDI discovery
//! subpage. Edits save at once when the input is valid. The video side is the media bin's input state in rows
//! (`media::video_inputs_settings`).

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, Anchor, AnyElement, Bounds, Context, Entity, Pixels, Point, SharedString,
    Subscription, Window,
};
use orbit_ui::controls::{
    range_state, ActionButton, ButtonVariant, CheckboxField, ContextMenu, IconButton, MenuEntry,
    MenuItem, Popover, RangeInput, SegmentedControl, SegmentedOption, SliderEvent, SliderState,
    TabItem, TabList, TextInput,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::audio_inputs::MODES;
use super::audio_routing as routing;
use super::rows::{
    blur_on_outside, column, group, link_row, setting_field_row, setting_row, source_menu_trigger,
    subpage_header, toggle_row, InputList, InputListAction, InputListState,
};
use super::ui::heading;
use super::view::SettingsView;
use crate::media::{
    audio_channels::{apply_capture_fields, AudioCaptureEdit, AudioChannels},
    VideoInputs,
};

pub const NDI_PAGE: &str = "ndiDiscovery";
#[derive(Clone)]
pub(crate) enum AudioSource {
    None,
    Device(String, u64),
    Ndi(Value),
}

impl AudioSource {
    pub fn name(&self) -> Option<String> {
        match self {
            Self::None => None,
            Self::Device(name, _) => Some(name.clone()),
            Self::Ndi(source) => source["name"].as_str().map(str::to_owned),
        }
    }

    pub fn apply(self, input: &mut Value) {
        let mut capture =
            routing::select_source_type(&input["capture"], matches!(self, Self::Ndi(_)));
        match self {
            Self::None => capture["deviceName"] = json!(""),
            Self::Device(name, channels) => {
                capture["deviceName"] = json!(name);
                let used = capture["routing"]["sourceChannels"].as_u64().or_else(|| {
                    capture["channels"]
                        .as_array()?
                        .iter()
                        .filter_map(Value::as_u64)
                        .max()
                });
                if channels > 0
                    && (Self::None.selected(&input["capture"])
                        || used.is_none_or(|used| used > channels))
                {
                    if let Some(fields) = capture.as_object_mut() {
                        fields.remove("routing");
                    }
                    capture["channels"] = json!([1, channels.min(2)]);
                }
            }
            Self::Ndi(source) => capture["ndiSource"] = source,
        }
        input["capture"] = capture;
    }

    pub(crate) fn selected(&self, capture: &Value) -> bool {
        match self {
            Self::None => {
                capture["deviceName"].as_str().unwrap_or("").is_empty()
                    && capture["ndiSource"].is_null()
            }
            Self::Device(name, _) => capture["deviceName"] == name.as_str(),
            Self::Ndi(source) => capture["ndiSource"] == *source,
        }
    }
}

pub(crate) fn audio_source_label(capture: &Value, t: &Translator) -> String {
    capture["ndiSource"]["name"]
        .as_str()
        .or_else(|| {
            capture["deviceName"]
                .as_str()
                .filter(|name| !name.is_empty())
        })
        .map_or_else(|| t.t("inputs.audio.noSource"), str::to_owned)
}

pub(crate) fn audio_source_entries<'a>(
    selected: Option<&Value>,
    devices: impl IntoIterator<Item = (&'a str, u64)>,
    sources: &[Value],
    devices_status: &str,
    ndi_loading: bool,
    t: &Translator,
    select: impl Fn(AudioSource, &mut gpui::App) + 'static,
) -> Vec<MenuEntry> {
    let select = Rc::new(select);
    let item = |source: AudioSource| {
        let label = source
            .name()
            .unwrap_or_else(|| t.t("inputs.audio.noSource"));
        let checked = selected.is_some_and(|capture| source.selected(capture));
        let select = select.clone();
        MenuItem::new(label)
            .checked(checked)
            .on_click(move |_, _, cx| select(source.clone(), cx))
            .into()
    };
    let mut devices: Vec<_> = devices
        .into_iter()
        .filter(|(_, channels)| *channels > 0)
        .collect();
    if let Some(name) = selected
        .and_then(|capture| capture["deviceName"].as_str())
        .filter(|name| !name.is_empty())
    {
        if !devices.iter().any(|(device, _)| *device == name) {
            devices.insert(0, (name, 0));
        }
    }
    let mut entries = vec![
        item(AudioSource::None),
        MenuEntry::Separator,
        MenuEntry::Header(t.t("audioInputs.title").into()),
    ];
    if devices.is_empty() {
        entries.push(MenuItem::new(t.t(devices_status)).disabled(true).into());
    }
    entries.extend(
        devices
            .into_iter()
            .map(|(name, channels)| item(AudioSource::Device(name.to_owned(), channels))),
    );
    entries.extend([
        MenuEntry::Separator,
        MenuEntry::Header(t.t("videoInputs.title").into()),
    ]);
    let sources = crate::media::video_inputs::ndi_source_options(
        selected.and_then(|capture| capture.get("ndiSource")),
        sources,
    );
    if sources.is_empty() {
        let key = if ndi_loading {
            "ndi.discovering"
        } else {
            "ndi.noSources"
        };
        entries.push(MenuItem::new(t.t(key)).disabled(true).into());
    }
    entries.extend(
        sources
            .into_iter()
            .map(|source| item(AudioSource::Ndi(source))),
    );
    entries
}

pub struct InputTab {
    side: &'static str,
    video: Option<Entity<VideoInputs>>,
    audio_channels: Option<Entity<AudioChannels>>,
    routing_open: bool,
    links_open: bool,
    audio_menu: Option<AudioMenu>,
    audio_list: Option<Entity<InputListState>>,
    transition: Option<(u64, Entity<SliderState>, Subscription)>,
    /// What is wrong with the extra hosts that were typed, `settings.ndiDiscovery.extraIpsInvalid`.
    pub ndi_error: Option<String>,
}

#[derive(Clone, Copy)]
enum AudioMenu {
    Add(Point<Pixels>),
    Source(Bounds<Pixels>),
}

impl Default for InputTab {
    fn default() -> Self {
        Self {
            side: "video",
            video: None,
            audio_channels: None,
            routing_open: false,
            links_open: false,
            audio_menu: None,
            audio_list: None,
            transition: None,
            ndi_error: None,
        }
    }
}

impl InputTab {
    pub fn audio_shown(&self) -> bool {
        self.side == "audio"
    }
}

impl SettingsView {
    pub(super) fn select_side(&mut self, side: &'static str, cx: &mut Context<Self>) {
        if self.input_tab.side != side {
            self.hide_input_previews(cx);
            self.input_tab.side = side;
        }
        cx.notify();
    }

    pub(super) fn hide_input_previews(&mut self, cx: &mut Context<Self>) {
        if let Some(video) = &self.input_tab.video {
            video.update(cx, |video, cx| video.hide(cx));
        }
        if let Some(channels) = &self.input_tab.audio_channels {
            channels.update(cx, |channels, cx| channels.reset(cx));
        }
    }

    fn input_audio_transition_row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let saved = self.settings(cx)["generalSettings"]["inputAudioTransitionMs"]
            .as_u64()
            .unwrap_or_default();
        let state = match &self.input_tab.transition {
            Some((source, state, _)) if *source == saved => state.clone(),
            _ => {
                let state = range_state(0., 10., 0.1, saved as f32 / 1000., cx);
                let subscription =
                    cx.subscribe(&state, |view, _, event: &SliderEvent, cx| match event {
                        SliderEvent::Change(_) => cx.notify(),
                        SliderEvent::Release(value) => {
                            let ms = (value.end() * 1000.).round() as u64;
                            let settings = view.settings(cx);
                            let payload = super::persist::general_payload(
                                &settings,
                                &json!({"inputAudioTransitionMs": ms}),
                            );
                            view.save(payload, cx);
                        }
                    });
                self.input_tab.transition = Some((saved, state.clone(), subscription));
                state
            }
        };
        let value = state.read(cx).value().end();
        setting_field_row(
            "input-audio-transition",
            t.t("inputs.audio.transitionDuration"),
            div()
                .flex()
                .items_center()
                .gap(theme.metrics.space_sm)
                .child(
                    div().flex_1().min_w_0().child(
                        RangeInput::new(&state).label(t.t("inputs.audio.transitionDuration")),
                    ),
                )
                .child(format!("{value:.1} s")),
            cx,
        )
    }

    fn video_inputs_entity(&mut self, cx: &mut Context<Self>) -> Entity<VideoInputs> {
        let runtime = self.runtime.clone();
        let entity = self
            .input_tab
            .video
            .get_or_insert_with(|| cx.new(|cx| VideoInputs::for_settings(runtime, cx)))
            .clone();
        if self.inputs_visible {
            entity.update(cx, |video, cx| video.show(cx));
        }
        entity
    }

    fn show_audio_menu(&mut self, menu: AudioMenu, cx: &mut Context<Self>) {
        self.input_tab.audio_menu = Some(menu);
        if !self.audio_inputs.ndi_loading {
            self.audio_input_ndi_refresh(cx);
        }
        cx.notify();
    }

    fn audio_source_row(&self, capture: &Value, cx: &Context<Self>) -> AnyElement {
        let t = cx.global::<Translator>();
        setting_row(
            t.t("inputs.video.audioSource"),
            None,
            source_menu_trigger(
                "audio-input-source",
                audio_source_label(capture, t),
                cx.listener(move |view, bounds: &Bounds<Pixels>, _, cx| {
                    view.show_audio_menu(AudioMenu::Source(*bounds), cx);
                }),
            )
            .w(cx.theme().metrics.control_height * 8.),
            cx,
        )
    }

    fn audio_source_menu(&self, cx: &Context<Self>) -> Option<ContextMenu> {
        let (position, anchor) = match self.input_tab.audio_menu? {
            AudioMenu::Add(position) => (position, None),
            AudioMenu::Source(bounds) => (bounds.bottom_left(), Some(bounds)),
        };
        let add = anchor.is_none();
        let t = cx.global::<Translator>();
        let capture = self
            .audio_inputs
            .draft
            .as_ref()
            .map_or(&Value::Null, |draft| &draft["capture"]);
        let owner = cx.weak_entity();
        let weak = owner.clone();
        let entries = audio_source_entries(
            (!add).then_some(capture),
            self.audio_inputs
                .devices
                .iter()
                .map(|(name, channels)| (name.as_str(), *channels)),
            &self.audio_inputs.ndi_sources,
            "inputs.audio.noDevices",
            self.audio_inputs.ndi_loading,
            t,
            move |source, cx| {
                weak.update(cx, |view, cx| {
                    if add {
                        view.input_tab.routing_open = false;
                        view.input_tab.links_open = false;
                        view.audio_input_add(source, cx);
                    } else {
                        view.audio_input_change(|draft| source.apply(draft), cx);
                    }
                })
                .ok();
            },
        );
        let menu = ContextMenu::new(
            "audio-input-source-menu",
            position,
            entries,
            move |_, _, cx| {
                owner
                    .update(cx, |view, cx| {
                        view.input_tab.audio_menu = None;
                        cx.notify();
                    })
                    .ok();
            },
        );
        Some(match anchor {
            Some(bounds) => menu.attached_to(bounds).width(bounds.size.width),
            None => menu,
        })
    }

    fn audio_fields(
        &mut self,
        draft: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let id = draft["id"].as_str().unwrap_or("").to_string();
        let capture = draft["capture"].clone();
        let mode = draft["behaviorMode"].as_str().unwrap_or("off").to_string();
        let name = self.field_state(
            &format!("audio-input-name-{id}"),
            draft["title"].as_str().unwrap_or(""),
            window,
            cx,
            std::rc::Rc::new(|view, name, cx| {
                view.audio_input_change(|d| d["title"] = json!(name), cx)
            }),
            false,
        );
        let name_field = blur_on_outside(div().id("audio-input-name-field"), &name)
            .debug_selector(|| "audio-input-name-field".into())
            .child(TextInput::new("audio-input-name", &name).label(t.t("common.name")));
        let mut rows = vec![setting_field_row(
            "audio-input-name-row",
            t.t("common.name"),
            name_field,
            cx,
        )];
        rows.push(self.audio_source_row(&capture, cx));

        let weak = cx.weak_entity();
        rows.push(setting_row(
            t.t("audioInputs.mode"),
            Some(t.t(&format!("inputs.audio.mode.hint.{mode}")).into()),
            div()
                .flex()
                .items_center()
                .gap(theme.metrics.space_xs)
                .child(
                    SegmentedControl::new(
                        "audio-input-mode",
                        t.t("audioInputs.mode"),
                        MODES
                            .iter()
                            .map(|value| {
                                SegmentedOption::text(
                                    value.to_string(),
                                    t.t(&format!("audioInputs.mode.{value}")),
                                )
                            })
                            .collect(),
                        mode.clone(),
                    )
                    .on_change(move |value, _, cx| {
                        weak.update(cx, |view, cx| {
                            view.input_tab.links_open = false;
                            view.audio_input_change(|d| d["behaviorMode"] = json!(value), cx)
                        })
                        .ok();
                    }),
                )
                .children((mode == "auto-on").then(|| self.audio_links_button(draft, cx))),
            cx,
        ));
        let source_group = group(std::mem::take(&mut rows), cx);
        let source_ready = capture["deviceName"]
            .as_str()
            .is_some_and(|name| !name.is_empty())
            || capture["ndiSource"]["name"]
                .as_str()
                .is_some_and(|name| !name.is_empty());
        let open = self.input_tab.routing_open && source_ready;
        let routing_button =
            ActionButton::new("audio-input-routing", t.t("settings.audio.routing"))
                .compact()
                .variant(ButtonVariant::Secondary)
                .disabled(!source_ready)
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.input_tab.routing_open = !open;
                    cx.notify();
                }));
        let channels = self.audio_channels_entity(cx);
        let device_channels = self
            .audio_inputs
            .devices
            .iter()
            .find_map(|(name, channels)| {
                (capture["deviceName"] == name.as_str()).then_some(*channels)
            });
        let capture = if source_ready { &capture } else { &Value::Null };
        rows.extend(channels.update(cx, |channels, cx| {
            channels.set_source(
                (Value::Null, draft["id"].clone()),
                capture,
                device_channels,
                self.inputs_visible,
                cx,
            );
            let mut rows = Vec::from(channels.render_levels(window, cx));
            rows.push(channels.render_block(Some(routing_button.into_any_element()), cx));
            rows
        }));
        let routing_fields = open.then(|| self.audio_input_routing_fields(draft, window, cx));
        column(cx)
            .child(source_group)
            .child(group(rows, cx))
            .children(routing_fields)
            .into_any_element()
    }

    fn audio_links_button(&self, draft: &Value, cx: &Context<Self>) -> Popover {
        let t = cx.global::<Translator>();
        let theme = *cx.theme();
        let open = self.input_tab.links_open;
        let weak = cx.weak_entity();
        let popover = Popover::new(
            "audio-input-links",
            IconButton::new("audio-input-links", "settings", t.t("audioInputs.links"))
                .inline()
                .selected(open)
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.input_tab.links_open = !open;
                    cx.notify();
                })),
        )
        .anchor(Anchor::TopRight)
        .on_dismiss(move |_, _, cx| {
            weak.update(cx, |view, cx| {
                view.input_tab.links_open = false;
                cx.notify();
            })
            .ok();
        });
        if open {
            let video_inputs = self.runtime.content.read(cx).workspace["videoInputs"].as_array();
            let links = draft["linkedVideoInputIds"].as_array();
            let checkboxes =
                video_inputs
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(index, input)| {
                        let id = input["id"].as_str()?.to_owned();
                        let title = crate::media::video_inputs::video_input_label(input, index, t);
                        let linked =
                            links.is_some_and(|links| links.iter().any(|entry| entry == &id));
                        let weak = cx.weak_entity();
                        Some(
                            CheckboxField::new(
                                SharedString::from(format!("audio-link-{id}")),
                                title,
                                linked,
                            )
                            .on_change(move |on, _, cx| {
                                weak.update(cx, |view, cx| {
                                    view.audio_input_change(
                                        |draft| {
                                            let mut links = draft["linkedVideoInputIds"]
                                                .as_array()
                                                .cloned()
                                                .unwrap_or_default();
                                            links.retain(|entry| entry != &id);
                                            if on {
                                                links.push(json!(id));
                                            }
                                            draft["linkedVideoInputIds"] = json!(links);
                                        },
                                        cx,
                                    );
                                })
                                .ok();
                            }),
                        )
                    });
            popover.content(
                div()
                    .id("audio-input-links-list")
                    .debug_selector(|| "audio-input-links-list".into())
                    .flex()
                    .flex_col()
                    .gap(theme.metrics.space_xs)
                    .min_w(theme.metrics.control_height * 8.)
                    .max_h(theme.metrics.row_height * 12.)
                    .overflow_y_scroll()
                    .p(theme.metrics.panel_padding)
                    .rounded(theme.metrics.radius_md)
                    .border_1()
                    .border_color(theme.colors.border)
                    .bg(theme.colors.popover_bg)
                    .shadow(theme.shadow_soft())
                    .child(div().child(t.t("videoInputs.title")))
                    .children(checkboxes),
            )
        } else {
            popover
        }
    }

    fn audio_channels_entity(&mut self, cx: &mut Context<Self>) -> Entity<AudioChannels> {
        self.input_tab
            .audio_channels
            .get_or_insert_with(|| {
                let host = self.runtime.host.clone();
                let channels = cx.new(|_| AudioChannels::new(host, "audio-input"));
                cx.observe(&channels, |_, _, cx| cx.notify()).detach();
                cx.subscribe(&channels, |view, _, edit: &AudioCaptureEdit, cx| {
                    if view
                        .audio_inputs
                        .draft
                        .as_ref()
                        .is_some_and(|draft| draft["id"] == edit.0 .1)
                    {
                        view.audio_input_change(
                            |draft| apply_capture_fields(&mut draft["capture"], &edit.1),
                            cx,
                        );
                    }
                })
                .detach();
                channels
            })
            .clone()
    }

    fn audio_side(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.poll_audio_inputs(cx);
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let available = !self.runtime.content.read(cx).workspace_path.is_empty();
        let workspace = &self.runtime.content.read(cx).workspace;
        let video_inputs = workspace["videoInputs"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let inputs = orbit_host::effective_workspace_audio_inputs(
            workspace,
            &self.runtime.output.read(cx).settings,
        );
        let saved: Vec<_> = inputs
            .as_array()
            .into_iter()
            .flatten()
            .filter(|input| !crate::media::video_inputs::video_only_audio(input, video_inputs))
            .cloned()
            .collect();
        let draft = self.audio_inputs.draft.clone();
        let mut items: Vec<(String, String)> = saved
            .iter()
            .map(|input| {
                let id = input["id"].as_str().unwrap_or("").to_string();
                let title = match &draft {
                    Some(draft) if draft["id"] == id.as_str() => draft["title"].clone(),
                    _ => input["title"].clone(),
                };
                (id, title.as_str().unwrap_or("").to_string())
            })
            .collect();
        if let Some(draft) = &draft {
            if !saved.iter().any(|input| input["id"] == draft["id"]) {
                items.push((
                    draft["id"].as_str().unwrap_or("").to_string(),
                    draft["title"].as_str().unwrap_or("").to_string(),
                ));
            }
        }
        let (select_weak, remove_weak, move_weak) =
            (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        let list_state = self
            .input_tab
            .audio_list
            .get_or_insert_with(|| {
                let state = cx.new(|_| InputListState::default());
                cx.observe(&state, |_, _, cx| cx.notify()).detach();
                state
            })
            .clone();
        let list = InputList {
            id: "audio-inputs-list",
            items,
            selected: draft
                .as_ref()
                .and_then(|draft| draft["id"].as_str())
                .unwrap_or("")
                .to_string(),
            empty: t.t("inputs.audio.empty").into(),
            glyph: "audio-waveform",
            disabled: !available,
            allow_empty_name: true,
        }
        .render(
            &list_state,
            move |id, action, _, cx| {
                select_weak
                    .update(cx, |view, cx| {
                        let selected = view
                            .audio_inputs
                            .draft
                            .as_ref()
                            .is_some_and(|draft| draft["id"] == id);
                        if let InputListAction::Rename(title) = action {
                            if selected {
                                view.audio_input_edit(|draft| draft["title"] = json!(title), cx);
                            }
                            let saved = view.runtime.content.read(cx).workspace["audioInputs"]
                                .as_array()
                                .is_some_and(|inputs| inputs.iter().any(|input| input["id"] == id));
                            if saved {
                                view.audio_inputs_persist(
                                    move |current| {
                                        let mut inputs = current.to_vec();
                                        if let Some(input) =
                                            inputs.iter_mut().find(|input| input["id"] == id)
                                        {
                                            input["title"] = json!(title);
                                        }
                                        inputs
                                    },
                                    cx,
                                );
                            } else if selected {
                                view.audio_input_autosave(cx);
                            }
                            return;
                        }
                        if selected {
                            return;
                        }
                        view.audio_input_select(&id, cx);
                        view.input_tab.routing_open = false;
                        view.input_tab.links_open = false;
                    })
                    .ok();
            },
            IconButton::new("audio-inputs-list-add", "plus", t.t("inputs.add"))
                .disabled(!available)
                .on_click(cx.listener(|view, event: &gpui::ClickEvent, _, cx| {
                    view.show_audio_menu(AudioMenu::Add(event.position()), cx)
                })),
            move |id, _, cx| {
                remove_weak
                    .update(cx, |view, cx| view.audio_input_remove(id, cx))
                    .ok();
            },
            move |id, target, cx| {
                move_weak
                    .update(cx, |view, cx| {
                        view.audio_inputs_persist(
                            move |current| super::rows::move_input(current, &id, &target),
                            cx,
                        )
                    })
                    .ok();
            },
            cx,
        );
        let mut body = div()
            .flex()
            .flex_col()
            .gap(theme.metrics.control_gap)
            .child(list)
            .children(self.audio_source_menu(cx));
        if let Some(draft) = draft.filter(|draft| draft["capture"].is_object()) {
            body = body.child(self.audio_fields(&draft, window, cx));
            if let Some(error) = super::audio_inputs::input_error(&draft) {
                body = body.child(
                    div()
                        .id("audio-input-invalid")
                        .text_size(theme.metrics.font_sm)
                        .text_color(theme.colors.text_muted)
                        .child(t.t(error)),
                );
            }
        }
        if self.audio_inputs.draft.is_none() {
            if let Some(channels) = &self.input_tab.audio_channels {
                channels.update(cx, |channels, cx| channels.reset(cx));
            }
        }
        body.children(self.audio_inputs.error.clone().map(|error| {
            div()
                .id("audio-input-error")
                .text_size(theme.metrics.font_sm)
                .text_color(theme.colors.warning)
                .child(if error.starts_with("audioInputs.") {
                    t.t(&error)
                } else {
                    error
                })
        }))
        .into_any_element()
    }

    pub(super) fn inputs_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.page == Some(NDI_PAGE) {
            return self.ndi_discovery_page(window, cx);
        }
        let t = *cx.global::<Translator>();
        let weak = cx.weak_entity();
        let video = self.input_tab.side == "video";
        let body = if video {
            self.video_inputs_entity(cx).into_any_element()
        } else {
            self.audio_side(window, cx)
        };
        let open = cx.weak_entity();
        column(cx)
            .id("settings-inputs")
            .child(heading(t.t("settings.nav.inputs"), cx))
            .child(
                TabList::new(
                    "inputs-type",
                    t.t("inputs.type"),
                    vec![
                        TabItem::new("video", t.t("videoInputs.title")),
                        TabItem::new("audio", t.t("audioInputs.title")),
                    ],
                    if video { "video" } else { "audio" },
                )
                .equal_width()
                .on_change(move |side, _, cx| {
                    weak.update(cx, |view, cx| view.select_side(side, cx)).ok();
                }),
            )
            .child(body)
            .child(group([self.input_audio_transition_row(cx)], cx))
            .child(group(
                [link_row(
                    "ndi-discovery-link",
                    None,
                    t.t("settings.ndiDiscovery.title"),
                    move |_, cx| {
                        open.update(cx, |view, cx| view.open_page(NDI_PAGE, cx))
                            .ok();
                    },
                    cx,
                )],
                cx,
            ))
            .into_any_element()
    }

    /// `commitGroups`: the entries trimmed and joined; unchanged groups are not saved.
    pub(super) fn commit_ndi_groups(&mut self, value: &str, cx: &mut Context<Self>) {
        let Some(next) = orbit_host::ndi_find_options::normalize_groups(value) else {
            return;
        };
        if next
            != self.settings(cx)["generalSettings"]["ndiGroups"]
                .as_str()
                .unwrap_or("")
        {
            self.patch_general(json!({ "ndiGroups": next }), cx);
        }
    }

    /// `commitExtraIps`: addresses and host names only; anything else is reported and not saved.
    pub(super) fn commit_ndi_extra_ips(&mut self, value: &str, cx: &mut Context<Self>) {
        let Some(next) = orbit_host::ndi_find_options::normalize_extra_ips(value) else {
            self.input_tab.ndi_error = Some("settings.ndiDiscovery.extraIpsInvalid".into());
            cx.notify();
            return;
        };
        self.input_tab.ndi_error = None;
        if next
            != self.settings(cx)["generalSettings"]["ndiExtraIps"]
                .as_str()
                .unwrap_or("")
        {
            self.patch_general(json!({ "ndiExtraIps": next }), cx);
        }
        cx.notify();
    }

    /// `NdiDiscoveryPage`: the finder options of NDI source discovery.
    fn ndi_discovery_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let general = self.settings(cx)["generalSettings"].clone();
        let text = |key: &str| general[key].as_str().unwrap_or("").to_string();
        let groups = self.text_control(
            "ndi-discovery-groups",
            &text("ndiGroups"),
            window,
            cx,
            |view, value, cx| view.commit_ndi_groups(&value, cx),
        );
        let extra_ips = self.text_control(
            "ndi-discovery-extra-ips",
            &text("ndiExtraIps"),
            window,
            cx,
            |view, value, cx| view.commit_ndi_extra_ips(&value, cx),
        );
        let weak = cx.weak_entity();
        let back = cx.weak_entity();
        let rows = group(
            [
                toggle_row(
                    "ndi-discovery-local",
                    t.t("settings.ndiDiscovery.showLocal"),
                    Some(t.t("settings.ndiDiscovery.showLocalDescription").into()),
                    general["ndiShowLocalSources"].as_bool().unwrap_or(true),
                    move |value, _, cx| {
                        weak.update(cx, |view, cx| {
                            view.patch_general(json!({ "ndiShowLocalSources": value }), cx)
                        })
                        .ok();
                    },
                    cx,
                ),
                setting_row(
                    t.t("settings.ndiDiscovery.groups"),
                    Some(t.t("settings.ndiDiscovery.groupsDescription").into()),
                    div().w(px(420.)).child(groups),
                    cx,
                ),
                setting_row(
                    t.t("settings.ndiDiscovery.extraIps"),
                    Some(t.t("settings.ndiDiscovery.extraIpsDescription").into()),
                    div().w(px(420.)).child(extra_ips),
                    cx,
                ),
            ],
            cx,
        );
        column(cx)
            .id("settings-ndi-discovery")
            .child(subpage_header(
                "ndi-discovery-back",
                t.t("settings.ndiDiscovery.back"),
                t.t("settings.ndiDiscovery.title"),
                move |_, cx| {
                    back.update(cx, |view, cx| {
                        view.input_tab.ndi_error = None;
                        view.close_page(cx)
                    })
                    .ok();
                },
                cx,
            ))
            .child(rows)
            .children(self.input_tab.ndi_error.clone().map(|key| {
                div()
                    .id("ndi-discovery-error")
                    .text_color(theme.colors.warning)
                    .child(t.t(&key))
            }))
            .into_any_element()
    }
}
