use gpui::{
    div, prelude::*, AnyElement, Context, Div, Entity, IntoElement, Role, ScrollHandle,
    SharedString, Stateful, Subscription, Window,
};
use orbit_ui::controls::{
    ActionButton, ButtonVariant, EmptyState, InputState, Scrollbar, SegmentedControl,
    SegmentedOption,
};
use orbit_ui::{icon, ActiveTheme, Translator};
use serde_json::Value;

use crate::state::runtime::{output_call, Runtime};

use super::video::VideoSection;
use super::{initial_panel, persist, PANELS};

/// The official runtime installer. Linux has no separate one, so its link opens the SDK page.
const NDI_DOWNLOAD: &str = if cfg!(windows) {
    "https://ndi.link/NDIRedistV6"
} else if cfg!(target_os = "macos") {
    "https://ndi.link/NDIRedistV6Apple"
} else {
    "https://ndi.video/for-developers/ndi-sdk/download/"
};

fn shows_ndi(panel: &str) -> bool {
    matches!(panel, "video" | "audio" | "inputs")
}

/// The Settings window body: navigation on the left, the selected panel on the right. Panels are `impl` blocks
/// in their own files, so each one sits next to the React file it ports.
pub struct SettingsView {
    pub(super) runtime: Runtime,
    pub(super) panel: &'static str,
    pub(super) inputs_visible: bool,
    /// The last failure of a save, shown above the panel until the next successful one.
    pub(super) status: Option<SharedString>,
    pub(super) general: super::general::General,
    pub(super) appearance: Option<super::appearance::Sliders>,
    pub(super) audio: super::audio::Audio,
    pub(super) mcp: super::mcp::Panel,
    pub(super) remote: super::remote::Remote,
    pub(super) groups: super::groups::Groups,
    pub(super) shortcuts: super::shortcuts::Shortcuts,
    pub(super) backup: super::backup::Backup,
    pub(super) sync: super::sync::SyncPanel,
    pub(super) services: super::services::Services,
    pub(super) video: super::video::Video,
    pub(super) triggers: super::triggers::Triggers,
    pub(super) looks: super::audience_looks::Looks,
    pub(super) audio_inputs: super::audio_inputs::AudioInputs,
    pub(super) timecode: super::timecode::Timecode,
    pub(super) link: super::network_link::NetworkLink,
    pub(super) membership: super::membership::Membership,
    pub(super) collaboration: super::collaboration::Collaboration,
    pub(super) clear_groups: super::clear_groups::ClearGroups,
    show_clear_groups: bool,
    /// The MIDI and OSC tab of the Remote control panel.
    pub(super) show_triggers: bool,
    pub(super) composition: super::composition::Composition,
    pub(super) capture: super::capture::Capture,
    pub(super) optional_capture_codecs: Option<Vec<orbit_host::CaptureCodec>>,
    pub(super) patterns: super::patterns::Patterns,
    /// The Screens window shows the video panel alone, without the navigation.
    standalone: Option<&'static str>,
    /// The registered workspaces the General panel switches between. Absent in a view built without a shell.
    pub(super) workspaces: Option<gpui::Entity<crate::workspaces::Workspaces>>,
    pub(super) inputs: super::inputs::Inputs,
    /// The open subpage of the selected panel, as the panels' `useState` of an opened row.
    pub(super) page: Option<&'static str>,
    pub(super) media_settings: super::media_settings::MediaSettings,
    pub(super) slide_labels: super::slide_labels::SlideLabels,
    pub(super) screen_options: super::screen_options::ScreenOptions,
    pub(super) input_tab: super::input_tab::InputTab,
    pub(super) search_input: Option<(Entity<InputState>, Subscription)>,
    ndi_missing: bool,
    ndi_checking: bool,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(runtime: Runtime, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = vec![
            cx.observe(&runtime.freesound, |_, _, cx| cx.notify()),
            cx.observe(&runtime.output, |_, _, cx| cx.notify()),
            cx.observe(&runtime.content, |view, content, cx| {
                let content = content.read(cx);
                view.services.sync_cleanup_workspace(content);
                cx.notify();
            }),
            cx.observe(&runtime.capture, |_, _, cx| cx.notify()),
            cx.observe(&runtime.status, |_, _, cx| cx.notify()),
        ];
        let workspaces = cx
            .try_global::<crate::workspaces::SharedWorkspaces>()
            .map(|shared| shared.0.clone());
        if let Some(workspaces) = &workspaces {
            subscriptions.push(cx.observe(workspaces, |_, _, cx| cx.notify()));
        }
        Self {
            runtime,
            panel: PANELS[0].0,
            inputs_visible: true,
            status: None,
            general: Default::default(),
            appearance: None,
            audio: Default::default(),
            mcp: Default::default(),
            remote: Default::default(),
            groups: Default::default(),
            shortcuts: Default::default(),
            backup: Default::default(),
            sync: Default::default(),
            services: Default::default(),
            video: Default::default(),
            triggers: Default::default(),
            looks: Default::default(),
            audio_inputs: Default::default(),
            timecode: Default::default(),
            link: Default::default(),
            membership: Default::default(),
            collaboration: Default::default(),
            clear_groups: Default::default(),
            show_clear_groups: false,
            show_triggers: false,
            composition: Default::default(),
            capture: Default::default(),
            optional_capture_codecs: None,
            patterns: Default::default(),
            standalone: None,
            workspaces,
            inputs: Default::default(),
            page: None,
            media_settings: Default::default(),
            slide_labels: Default::default(),
            screen_options: Default::default(),
            input_tab: Default::default(),
            search_input: None,
            ndi_missing: false,
            ndi_checking: false,
            _subscriptions: subscriptions,
        }
    }

    /// The Screens window: the video panel with no navigation.
    pub fn screens(runtime: Runtime, cx: &mut Context<Self>) -> Self {
        let mut view = Self::new(runtime, cx);
        view.panel = "video";
        view.standalone = Some("video");
        view.check_ndi(cx);
        view
    }

    pub fn select(&mut self, panel: &str, cx: &mut Context<Self>) {
        let check_updates = panel == super::CHECK_UPDATES_PANEL;
        let panel = if check_updates { "updates" } else { panel };
        if self
            .search_input
            .as_ref()
            .is_some_and(|(input, _)| !input.read(cx).value().is_empty())
        {
            self.search_input = None;
            cx.notify();
        }
        let looks = panel == super::LOOKS_PANEL;
        if panel == super::PATTERNS_PANEL {
            self.video.section = VideoSection::Patterns;
            cx.notify();
        } else if looks {
            self.video.section = VideoSection::Looks;
            cx.notify();
        }
        let clear = panel == super::CLEAR_GROUPS_PANEL;
        if (clear || panel == "groups") && clear != self.show_clear_groups {
            self.show_clear_groups = clear;
            cx.notify();
        }
        let triggers = panel == super::TRIGGERS_PANEL;
        if (triggers || panel == "remote") && triggers != self.show_triggers {
            self.show_triggers = triggers;
            cx.notify();
        }
        let panel = initial_panel(if looks || panel == super::PATTERNS_PANEL {
            "video"
        } else if clear {
            "groups"
        } else if triggers {
            "remote"
        } else if panel == super::VIDEO_INPUTS_PANEL {
            self.select_side("video", cx);
            self.close_page(cx);
            "inputs"
        } else {
            panel
        });
        if self.panel != panel {
            self.hide_input_previews(cx);
            self.mask_capture_key(cx);
            self.panel = panel;
            if panel == "integrations" {
                let host = self.runtime.host.clone();
                self.runtime
                    .freesound
                    .update(cx, |account, cx| account.restore(host, cx));
            }
            if panel == "backup" {
                self.load_backup(cx);
            }
            self.page = None;
            self.status = None;
            if shows_ndi(panel) {
                self.check_ndi(cx);
            }
            cx.notify();
        }
        if check_updates {
            self.run_update(false, cx);
        }
    }

    pub(crate) fn edit_group(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.select("groups", cx);
        self.begin_group_rename(id, window, cx);
    }

    pub(super) fn open_page(&mut self, page: &'static str, cx: &mut Context<Self>) {
        self.hide_input_previews(cx);
        self.page = Some(page);
        self.status = None;
        cx.notify();
    }

    pub(super) fn close_page(&mut self, cx: &mut Context<Self>) {
        self.page = None;
        cx.notify();
    }

    pub(crate) fn set_inputs_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.inputs_visible = visible;
        if !visible {
            self.hide_input_previews(cx);
        }
        cx.notify();
    }

    /// The settings every panel reads: what the host last saved.
    pub(super) fn settings(&self, cx: &gpui::App) -> std::sync::Arc<Value> {
        std::sync::Arc::new(persist::shown(&self.runtime, cx))
    }

    /// Saves global settings and shows a failure above the panel.
    pub(super) fn save(&mut self, payload: Value, cx: &mut Context<Self>) {
        let task = persist::save(&self.runtime, cx, payload);
        self.report(task, cx);
    }

    pub(super) fn report(
        &mut self,
        task: gpui::Task<Result<Value, String>>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |view, cx| {
            let result = task.await;
            view.update(cx, |view, cx| {
                view.status = result.err().map(|error| {
                    let t = *cx.global::<Translator>();
                    t.format("status.workspace.saveFailed", &[("error", &error)])
                        .into()
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A panel failure that is not a save, such as a device list that could not load.
    pub(super) fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.status = Some(message.into());
        cx.notify();
    }

    /// Looks for the NDI runtime in this process, for inputs, and in the output process, for senders.
    fn check_ndi(&mut self, cx: &mut Context<Self>) {
        if self.ndi_checking {
            return;
        }
        self.ndi_checking = true;
        cx.notify();
        let host = self.runtime.host.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_spawn(async move {
                    let status = host.invoke("getNdiStatus", Vec::new())?;
                    if status["ndiRuntimeAvailable"] != true {
                        return Ok(status);
                    }
                    output_call(&host, "getNdiStatus", Vec::new())
                })
                .await;
            view.update(cx, |view, cx| {
                view.ndi_checking = false;
                match result {
                    Ok(status) => view.ndi_missing = status["ndiRuntimeAvailable"] != true,
                    Err(error) => view.fail(error, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn external_link(
        &self,
        id: &'static str,
        label: &str,
        url: &'static str,
        cx: &mut Context<Self>,
    ) -> ActionButton {
        ActionButton::new(id, cx.global::<Translator>().t(label))
            .variant(ButtonVariant::Secondary)
            .on_click(cx.listener(move |view, _, _, cx| {
                view.host_call(
                    "openExternalUrl",
                    vec![Value::from(url)],
                    cx,
                    |view, result, cx| {
                        if let Err(error) = result {
                            view.fail(error, cx);
                        }
                    },
                );
            }))
    }

    fn ndi_missing_section(&self, cx: &mut Context<Self>) -> Div {
        let metrics = cx.theme().metrics;
        let t = *cx.global::<Translator>();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(metrics.space_sm)
            .child(
                div()
                    .id("settings-ndi-missing")
                    .text_size(metrics.font_sm)
                    .child(t.t("screenSettings.ndiRuntimeMissing")),
            )
            .child(self.external_link(
                "settings-ndi-download",
                "settings.ndiDownload",
                NDI_DOWNLOAD,
                cx,
            ))
            .child(
                ActionButton::new("settings-ndi-check", t.t("settings.ndiCheckAgain"))
                    .variant(ButtonVariant::Secondary)
                    .disabled(self.ndi_checking)
                    .on_click(cx.listener(|view, _, _, cx| view.check_ndi(cx))),
            )
    }

    /// The NDI SDK license requires a link to ndi.video close to every place where NDI is selected.
    fn ndi_website(&self, cx: &mut Context<Self>) -> Option<Div> {
        let video = self.panel == "video";
        if !shows_ndi(self.panel) || (video && self.video.section != VideoSection::Outputs) {
            return None;
        }
        let padding = cx.theme().metrics.panel_padding;
        let link = self
            .external_link(
                "settings-ndi-website",
                "settings.ndiWebsite",
                "https://ndi.video/",
                cx,
            )
            .variant(ButtonVariant::Ghost)
            .compact();
        Some(content_column(
            div()
                .flex()
                .when(video, |row| row.px(padding).pb(padding))
                .child(link)
                .into_any_element(),
        ))
    }

    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        if self.settings(cx).is_null() {
            return EmptyState::new(t.t("status.workspace.loading")).into_any_element();
        }
        match self.panel {
            "general" => self.general_panel(window, cx),
            "appearance" => self.appearance_panel(window, cx),
            "audio" => self.audio_panel(window, cx),
            "remote" => {
                let weak = cx.weak_entity();
                let sections = SegmentedControl::new(
                    "remote-sections",
                    t.t("settings.nav.remote"),
                    vec![
                        SegmentedOption::text(false, t.t("settings.remote.network")),
                        SegmentedOption::text(true, t.t("settings.remote.triggers")),
                    ],
                    self.show_triggers,
                )
                .on_change(move |triggers, _, cx| {
                    weak.update(cx, |view, cx| {
                        view.show_triggers = triggers;
                        cx.notify();
                    })
                    .ok();
                });
                let panel = if self.show_triggers {
                    self.triggers_panel(window, cx)
                } else {
                    self.remote_panel(window, cx)
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(cx.theme().metrics.panel_gap)
                    .child(div().flex_none().self_start().child(sections))
                    .child(panel)
                    .into_any_element()
            }
            "mcp" => self.mcp_panel(window, cx),
            "integrations" => self.integrations_panel(cx),
            "groups" => {
                let weak = cx.weak_entity();
                let metrics = cx.theme().metrics;
                let sections = SegmentedControl::new(
                    "groups-sections",
                    t.t("settings.nav.groups"),
                    vec![
                        SegmentedOption::text(false, t.t("settings.nav.groups")),
                        SegmentedOption::text(true, t.t("clearGroups.title")),
                    ],
                    self.show_clear_groups,
                )
                .on_change(move |clear, _, cx| {
                    weak.update(cx, |view, cx| {
                        view.show_clear_groups = clear;
                        cx.notify();
                    })
                    .ok();
                });
                let panel = if self.show_clear_groups {
                    self.clear_groups_panel(window, cx)
                } else {
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(self.groups_panel(window, cx))
                        .into_any_element()
                };
                div()
                    .flex()
                    .flex_col()
                    .when(!self.show_clear_groups, |this| this.h_full())
                    .gap(metrics.panel_gap)
                    .child(
                        div()
                            .flex_none()
                            .self_start()
                            .debug_selector(|| "settings-groups-tabs".into())
                            .child(sections),
                    )
                    .child(panel)
                    .into_any_element()
            }
            "keys" => self.keys_panel(window, cx),
            "backup" => self.backup_panel(cx),
            "sync" => self.sync_panel(window, cx),
            "collaboration" => self.collaboration_panel(window, cx),
            "slideLabels" => self.slide_labels_panel(cx),
            "inputs" => self.inputs_panel(window, cx),
            "media" => self.media_panel(cx),
            "capture" => self.capture_panel(window, cx),
            "video" => {
                let padding = cx.theme().metrics.panel_padding;
                let section = self.video.section;
                let weak = cx.weak_entity();
                let mut options = vec![SegmentedOption::text(
                    "outputs",
                    t.t("settings.video.outputs"),
                )];
                if self.standalone.is_none() {
                    options.push(SegmentedOption::text(
                        "options",
                        t.t("settings.screenOptions.title"),
                    ));
                }
                options.push(SegmentedOption::text("looks", t.t("audienceLooks.title")));
                options.push(SegmentedOption::text("patterns", t.t("testPatterns.title")));
                let selected = match section {
                    VideoSection::Patterns => "patterns",
                    VideoSection::Outputs => "outputs",
                    VideoSection::ScreenOptions => "options",
                    VideoSection::Looks => "looks",
                };
                let sections = SegmentedControl::new(
                    "video-sections",
                    t.t("settings.video.sections"),
                    options,
                    selected,
                )
                .on_change(move |value, _, cx| {
                    weak.update(cx, |view, cx| {
                        view.video.section = match value {
                            "options" => VideoSection::ScreenOptions,
                            "looks" => VideoSection::Looks,
                            "patterns" => VideoSection::Patterns,
                            _ => VideoSection::Outputs,
                        };
                        cx.notify();
                    })
                    .ok();
                });
                let panel = div()
                    .flex()
                    .flex_col()
                    .child(div().flex().p(padding).child(sections));
                match section {
                    VideoSection::Patterns => panel
                        .child(div().p(padding).child(self.patterns_panel(window, cx)))
                        .into_any_element(),
                    VideoSection::Looks => {
                        let looks = self.looks_panel(window, cx);
                        panel
                            .child(div().p(padding).child(looks))
                            .into_any_element()
                    }
                    VideoSection::ScreenOptions => {
                        let options = self.screen_options_section(cx);
                        panel
                            .child(div().p(padding).child(options))
                            .into_any_element()
                    }
                    VideoSection::Outputs => {
                        let video = self.video_panel(window, cx);
                        panel.child(video).into_any_element()
                    }
                }
            }
            "timecode" => self.timecode_panel(window, cx).into_any_element(),
            other => match self.service_panel(other, window, cx) {
                Some(panel) => panel,
                None => EmptyState::new(t.t("shell.region.unavailable")).into_any_element(),
            },
        }
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let status = self.status.clone();
        let overlays = self.output_target_overlays(cx);
        if self.standalone.is_some() {
            let body = self.body(window, cx);
            let capture = (self.video.section != VideoSection::Patterns)
                .then(|| self.capture_panel(window, cx));

            let content = div()
                .id("screens-content")
                .flex()
                .flex_col()
                .children(status.map(|status| {
                    div()
                        .id("settings-status")
                        .p(theme.metrics.panel_padding)
                        .text_color(theme.colors.warning)
                        .child(status)
                }))
                .child(content_column(body))
                .children(self.ndi_website(cx))
                .child(content_column(
                    div()
                        .flex()
                        .flex_col()
                        .p(theme.metrics.panel_padding)
                        .gap(theme.metrics.panel_gap)
                        .children(capture)
                        .when(self.ndi_missing, |column| {
                            column.child(self.ndi_missing_section(cx))
                        })
                        .into_any_element(),
                ));
            return scroll_area("screens-scroll", content, window, cx)
                .size_full()
                .children(overlays)
                .into_any_element();
        }
        let rows: Vec<AnyElement> = PANELS
            .iter()
            .map(|(id, glyph, label)| {
                let id: &'static str = id;
                let selected = self.panel == id;
                let (selected_bg, hover, accent_text) = (
                    theme.colors.selected,
                    theme.colors.accent_soft,
                    theme.colors.accent_text,
                );
                div()
                    .id(SharedString::from(format!("settings-nav-{id}")))
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(theme.metrics.control_gap)
                    .w_full()
                    .min_w_0()
                    .h(theme.metrics.control_height)
                    .px(theme.metrics.field_padding_x)
                    .rounded(theme.metrics.radius_sm)
                    .text_size(theme.metrics.font_sm)
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme.colors.text)
                    .cursor_pointer()
                    .when(selected, |this| {
                        this.bg(selected_bg).text_color(accent_text).child(
                            div()
                                .absolute()
                                .left_0()
                                .top(theme.metrics.space_xs)
                                .bottom(theme.metrics.space_xs)
                                .w(gpui::px(3.))
                                .rounded_r(theme.metrics.radius_xs)
                                .bg(accent_text),
                        )
                    })
                    .when(!selected, |this| this.hover(|style| style.bg(hover)))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(theme.metrics.space_lg * 1.5)
                            .child(icon(glyph).size(theme.metrics.font_sm).text_color(
                                if selected {
                                    accent_text
                                } else {
                                    theme.colors.text
                                },
                            )),
                    )
                    .child(div().min_w_0().truncate().child(t.t(label)))
                    .on_click(cx.listener(move |view, _, _, cx| view.select(id, cx)))
                    .into_any_element()
            })
            .collect();
        let nav = div()
            .id("settings-nav")
            .debug_selector(|| "settings-nav".into())
            .role(Role::TabList)
            .aria_label(t.t("settings.nav.sections"))
            .flex()
            .flex_col()
            .gap(gpui::px(1.))
            .children(rows);
        let (search, query) = self.search_control(window, cx);
        let searching = !query.trim().is_empty();
        let body = if searching {
            self.hide_input_previews(cx);
            self.search_results(&query, cx)
        } else {
            self.body(window, cx)
        };
        let fixed_groups = !searching && self.panel == "groups" && !self.show_clear_groups;
        let padding = theme.metrics.panel_padding;
        let content = div()
            .id(if searching {
                "settings-search-results"
            } else {
                "settings-content"
            })
            .bg(theme.colors.surface_bg)
            .when(searching || self.panel != "video", |this| this.p(padding))
            .flex()
            .flex_col()
            .gap(theme.metrics.panel_gap)
            .children(status.map(|status| {
                div()
                    .id("settings-status")
                    .text_color(theme.colors.warning)
                    .child(status)
            }))
            .child(content_column(body).when(fixed_groups, |column| column.flex_1().min_h_0()))
            .when(!searching, |content| content.children(self.ndi_website(cx)));
        let content_scroll = if searching {
            "settings-search-scroll"
        } else {
            "settings-page-scroll"
        };
        let nav = scroll_area("settings-nav-scroll", nav, window, cx);
        let content = if fixed_groups {
            div().flex_1().min_w_0().h_full().child(content.size_full())
        } else {
            scroll_area(content_scroll, content, window, cx)
        }
        .bg(theme.colors.surface_bg);
        div()
            .size_full()
            .flex()
            .children(overlays)
            .child(
                div()
                    .id("settings-nav-column")
                    .flex_none()
                    .w(gpui::px(208.))
                    .h_full()
                    .flex()
                    .flex_col()
                    .gap(theme.metrics.space_sm)
                    .p(theme.metrics.space_sm)
                    .border_r_1()
                    .border_color(theme.colors.border_strong)
                    .bg(theme.colors.panel_bg_strong)
                    .child(div().flex_none().child(search))
                    .child(nav)
                    .when(
                        !searching && self.ndi_missing && shows_ndi(self.panel),
                        |sidebar| sidebar.child(self.ndi_missing_section(cx)),
                    ),
            )
            .child(content)
            .into_any_element()
    }
}

fn scroll_area(
    id: &'static str,
    content: Stateful<Div>,
    window: &mut Window,
    cx: &mut gpui::App,
) -> Div {
    let handle = window
        .use_keyed_state(id, cx, |_, _| ScrollHandle::new())
        .read(cx)
        .clone();
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .pr(cx.theme().metrics.scrollbar_width())
        .child(
            content
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&handle),
        )
        .child(Scrollbar::vertical(id, &handle))
}

fn content_column(body: AnyElement) -> Div {
    div()
        .flex_none()
        .w_full()
        .max_w(gpui::px(super::rows::CONTENT_MAX_WIDTH))
        .mx_auto()
        .child(body)
}
