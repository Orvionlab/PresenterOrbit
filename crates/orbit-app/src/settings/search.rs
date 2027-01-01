use gpui::{div, prelude::*, AnyElement, Context, Window};
use orbit_ui::controls::{
    ActionButton, ButtonVariant, EmptyState, IconButton, InputEvent, InputState, TextInput,
};
use orbit_ui::{icon, ActiveTheme, Translator};

use super::video::VideoSection;
use super::view::SettingsView;
use super::{CLEAR_GROUPS_PANEL, LOOKS_PANEL, PANELS};

const SCREEN_OPTIONS: &str = "video/options";
const VIDEO_OUTPUTS: &str = "video/outputs";
const NDI_DISCOVERY: &str = "inputs/ndiDiscovery";
const COLLABORATION_SHARE: &str = "collaboration/share";
const MEDIA_SEARCH_PATHS: &str = "media/searchPaths";

// Each label is shared with the panel that owns the setting.
const SETTINGS: &[(&str, &[&str])] = &[
    ("integrations", &["soundboard.freesound", "freesound.login"]),
    (
        "general",
        &[
            "workspace.activeLabel",
            "settings.general.continuousPlaylist",
            "settings.general.language",
            "settings.copyright.enabled",
            "settings.copyright.placement",
            "settings.copyright.license",
            "settings.copyright.layout",
            "settings.general.launchAtLogin",
            "settings.general.startMinimized",
            "settings.general.minimizeToTray",
            "legal.privacy",
            "legal.terms",
        ],
    ),
    (
        "appearance",
        &[
            "settings.appearance.theme",
            "settings.appearance.accent",
            "settings.general.textScale",
            "settings.general.uiDensity",
        ],
    ),
    (
        "import",
        &[
            "settings.import.importProPresenter",
            "settings.import.importLegacyProPresenter",
            "settings.import.exportProPresenter",
            "settings.import.image",
            "settings.import.video",
            "settings.import.audio",
            "media.scaling",
            "media.behavior",
            "media.endBehavior",
            "media.playbackBehavior",
        ],
    ),
    (
        "backup",
        &[
            "backup.now",
            "backup.restore",
            "backup.frequency",
            "backup.keep",
        ],
    ),
    (
        "sync",
        &[
            "settings.sync.scopes",
            "settings.sync.package.export",
            "settings.sync.package.import",
        ],
    ),
    (
        "collaboration",
        &[
            "collab.share",
            "collab.join",
            "collab.deviceName",
            "collab.computers",
        ],
    ),
    (
        COLLABORATION_SHARE,
        &[
            "collab.role",
            "collab.duration",
            "collab.password",
            "collab.relay",
        ],
    ),
    (
        "groups",
        &[
            "settings.groups.add",
            "settings.groups.name",
            "settings.groups.color",
            "settings.groups.key",
        ],
    ),
    (
        CLEAR_GROUPS_PANEL,
        &[
            "clearGroups.add",
            "clearGroups.name",
            "clearGroups.icon",
            "clearGroups.tint",
        ],
    ),
    (
        "slideLabels",
        &[
            "settings.slideLabels.add",
            "settings.slideLabels.name",
            "settings.slideLabels.color",
        ],
    ),
    (
        "keys",
        &[
            "settings.keys.presentationShortcuts",
            "settings.keys.themeShortcuts",
        ],
    ),
    (
        super::TRIGGERS_PANEL,
        &[
            "settings.remote.osc.enabled",
            "settings.remote.midi.enabled",
            "automation.bindings.title",
            "automation.bindings.midiInputs",
            "automation.bindings.osc",
        ],
    ),
    (
        VIDEO_OUTPUTS,
        &[
            "screenLayout.addScreen",
            "screenLayout.outputTarget",
            "screenSettings.display",
            "screenSettings.createNdi",
            "screenSettings.ndiMode",
            "screenSettings.videoDelayFrames",
            "screenLayout.format",
            "screenLayout.corners",
            "screenLayout.edge-blend",
            "screenLayout.alpha",
            "screenSettings.keyFill.title",
            "screenSettings.projector.title",
        ],
    ),
    (
        super::PATTERNS_PANEL,
        &[
            "testPatterns.screen",
            "testPatterns.kind.color-bars",
            "testPatterns.identify",
        ],
    ),
    (SCREEN_OPTIONS, &["settings.general.bitDepth"]),
    (
        LOOKS_PANEL,
        &["audienceLooks.presets", "audienceLooks.transition"],
    ),
    (
        "capture",
        &[
            "capture.preset",
            "capture.screen",
            "capture.destination",
            "capture.directory",
            "capture.streamUrl",
            "capture.streamKey",
            "capture.codec",
            "capture.resolution",
            "capture.fps",
            "capture.bitrateKbps",
            "capture.audio",
            "capture.routing",
            "capture.saveLocalCopy",
        ],
    ),
    (
        "audio",
        &[
            "settings.audio.main",
            "settings.audio.sdiNdi",
            "settings.audio.inspector",
            "settings.audio.channelCount",
            "settings.audio.device",
            "settings.audio.level",
            "settings.audio.delay",
            "settings.audio.routing",
        ],
    ),
    (
        "inputs",
        &[
            "inputs.add",
            "videoInputs.title",
            "audioInputs.title",
            "ndi.source",
            "inputs.audio.channels",
            "audioInputs.latency",
            "audioInputs.routingMode",
        ],
    ),
    (
        NDI_DISCOVERY,
        &[
            "settings.ndiDiscovery.extraIps",
            "settings.ndiDiscovery.groups",
            "settings.ndiDiscovery.showLocal",
        ],
    ),
    (
        "timecode",
        &[
            "automation.timecode.engage",
            "automation.timecode.format",
            "automation.timecode.inputOffset",
            "automation.timecode.audioDevice",
            "automation.timecode.audioChannel",
            "automation.timecode.playlist",
        ],
    ),
    (
        "media",
        &[
            "settings.media.relinkMissing",
            "media.cleanup.title",
            "settings.media.altClick",
            "settings.media.foregroundAudioPresentation",
            "settings.media.foregroundAudioAnnouncements",
        ],
    ),
    (MEDIA_SEARCH_PATHS, &["settings.media.addSearchPath"]),
    (
        "remote",
        &[
            "settings.remote.enable",
            "settings.remote.address",
            "settings.remote.port",
            "settings.remote.password",
            "settings.remote.networkEnabled",
            "settings.remote.networkName",
            "settings.remote.stage.title",
            "settings.remote.browser.title",
            "settings.remote.browser.username",
            "settings.remote.api.title",
            "settings.remote.tcp.title",
            "settings.remote.proPresenter.title",
            "networkLink.title",
            "networkLink.membership.title",
        ],
    ),
    (
        "mcp",
        &[
            "settings.remote.mcp.enabled",
            "settings.remote.mcp.advanced",
            "settings.remote.mcp.key",
            "settings.remote.mcp.permissions",
            "settings.remote.mcp.allClients",
            "settings.remote.mcp.allPermissions",
            "settings.remote.mcp.setup",
        ],
    ),
    (
        "updates",
        &[
            "settings.updates.version",
            "settings.updates.check",
            "settings.updates.checkOnStartup",
        ],
    ),
];

impl SettingsView {
    pub(super) fn search_control(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, String) {
        let t = *cx.global::<Translator>();
        let label = t.t("settings.search.placeholder");
        let (input, _) = self.search_input.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(label.clone()));
            let subscription = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            (input, subscription)
        });
        let query = input.read(cx).value().to_string();
        let clear = input.clone();
        let theme = cx.theme();
        let control = div()
            .flex()
            .items_center()
            .gap(theme.metrics.control_gap)
            .child(icon("search").text_color(theme.colors.text_muted))
            .child(
                div()
                    .debug_selector(|| "settings-search-input".into())
                    .flex_1()
                    .min_w_0()
                    .child(
                        TextInput::new("settings-search", input)
                            .compact()
                            .label(label),
                    ),
            )
            .children((!query.is_empty()).then(|| {
                IconButton::new("settings-search-clear", "x", t.t("settings.search.clear"))
                    .on_click(move |_, window, cx| {
                        clear.update(cx, |input, cx| {
                            input.set_value("", window, cx);
                            input.focus(window, cx);
                        });
                    })
            }));
        (control.into_any_element(), query)
    }

    pub(super) fn search_results(&self, query: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let query = query.to_lowercase();
        let mut results = Vec::new();
        for &(destination, keys) in SETTINGS {
            let panel = destination.split('/').next().unwrap_or(destination);
            let Some((_, _, panel_key)) = PANELS.iter().find(|(id, _, _)| *id == panel) else {
                continue;
            };
            let section_key = match destination {
                CLEAR_GROUPS_PANEL => "clearGroups.title",
                VIDEO_OUTPUTS => "settings.video.outputs",
                SCREEN_OPTIONS => "settings.screenOptions.title",
                LOOKS_PANEL => "audienceLooks.title",
                super::PATTERNS_PANEL => "testPatterns.title",
                super::TRIGGERS_PANEL => "settings.remote.triggers",
                NDI_DISCOVERY => "settings.ndiDiscovery.title",
                MEDIA_SEARCH_PATHS => "settings.media.searchPaths",
                COLLABORATION_SHARE => "collab.share",
                _ => panel_key,
            };
            let path = if section_key == *panel_key {
                t.t(panel_key)
            } else {
                format!("{} · {}", t.t(panel_key), t.t(section_key))
            };
            let path_text = path.to_lowercase();
            let mut matching = keys
                .iter()
                .copied()
                .filter_map(|key| {
                    let label = t.t(key);
                    let text = label.to_lowercase();
                    let matches = query.split_whitespace().any(|word| text.contains(word))
                        && query
                            .split_whitespace()
                            .all(|word| text.contains(word) || path_text.contains(word));
                    matches.then_some((key, label))
                })
                .peekable();
            if matching.peek().is_none() {
                if query
                    .split_whitespace()
                    .all(|word| path_text.contains(word))
                {
                    results
                        .push(search_result(destination, section_key, path, cx).into_any_element());
                }
                continue;
            }
            results.push(
                super::ui::stack(cx)
                    .items_start()
                    .child(super::ui::heading(path, cx))
                    .children(
                        matching.map(|(key, label)| search_result(destination, key, label, cx)),
                    )
                    .into_any_element(),
            );
        }
        if results.is_empty() {
            return div()
                .debug_selector(|| "settings-search-empty".into())
                .child(EmptyState::new(t.t("settings.search.empty")))
                .into_any_element();
        }
        super::ui::stack(cx).children(results).into_any_element()
    }

    fn open_search_result(&mut self, destination: &'static str, cx: &mut Context<Self>) {
        let panel = match destination {
            VIDEO_OUTPUTS | SCREEN_OPTIONS => "video",
            NDI_DISCOVERY => "inputs",
            MEDIA_SEARCH_PATHS => "media",
            COLLABORATION_SHARE => "collaboration",
            other => other,
        };
        self.select(panel, cx);
        self.page = match destination {
            NDI_DISCOVERY => Some(super::input_tab::NDI_PAGE),
            MEDIA_SEARCH_PATHS => Some(super::media_settings::SEARCH_PATHS_PAGE),
            COLLABORATION_SHARE => Some(super::collaboration::SHARE_PAGE),
            _ => None,
        };
        match destination {
            VIDEO_OUTPUTS => self.video.section = VideoSection::Outputs,
            SCREEN_OPTIONS => self.video.section = VideoSection::ScreenOptions,
            _ => {}
        }
        cx.notify();
    }
}

fn search_result(
    destination: &'static str,
    key: &str,
    label: String,
    cx: &Context<SettingsView>,
) -> ActionButton {
    ActionButton::new(format!("settings-result-{destination}-{key}"), label)
        .variant(ButtonVariant::Ghost)
        .compact()
        .on_click(cx.listener(move |view, _, _, cx| view.open_search_result(destination, cx)))
}
