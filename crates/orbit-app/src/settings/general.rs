//! `GeneralSettingsPanel.tsx` and the general half of `settings-actions.ts`.

use super::ui::Field;
use gpui::{div, prelude::*, AnyElement, Context, SharedString, Window};
use orbit_ui::controls::{
    ActionButton, BusyDialog, ButtonVariant, CheckboxField, Select, SelectOption, TextInput,
    ToggleSwitch,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::persist::{self, general_payload};
use super::ui::{heading, muted, stack};
use super::view::SettingsView;

#[derive(Default)]
pub struct General {
    pub desktop_error: Option<SharedString>,
    pub saving_desktop: bool,
}

const DESKTOP_SETTINGS: [&str; 3] = ["launchAtLogin", "startMinimized", "minimizeToTray"];

impl SettingsView {
    /// `updateGeneralSettings`: one save with the patch applied to the saved general settings.
    pub(super) fn patch_general(&mut self, patch: Value, cx: &mut Context<Self>) {
        let settings = self.settings(cx);
        self.save(general_payload(&settings, &patch), cx);
    }

    /// A host call that may open an operating system dialog or touch devices; it never runs on the UI thread.
    pub(super) fn host_call(
        &mut self,
        method: &'static str,
        args: Vec<Value>,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<Value, String>, &mut Context<Self>) + 'static,
    ) {
        #[cfg(test)]
        self.runtime.sent.update(|sent| sent + 1);
        let host = self.runtime.host.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_spawn(async move { host.invoke(method, args) })
                .await;
            view.update(cx, |view, cx| then(view, result, cx)).ok();
        })
        .detach();
    }

    pub(super) fn set_desktop(
        &mut self,
        name: &'static str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if self.general.saving_desktop {
            return;
        }
        let settings = self.settings(cx);
        let mut general = settings["generalSettings"].clone();
        general[name] = json!(enabled);
        self.general.saving_desktop = true;
        self.general.desktop_error = None;
        // Only the general section is sent: the host applies the login item and the tray from it.
        let task = persist::save(&self.runtime, cx, json!({ "generalSettings": general }));
        cx.spawn(async move |view, cx| {
            let result = task.await;
            view.update(cx, |view, cx| {
                view.general.saving_desktop = false;
                if let Err(error) = result {
                    let t = *cx.global::<Translator>();
                    view.general.desktop_error = Some(
                        format!("{} {error}", t.t("settings.general.desktopSettingFailed")).into(),
                    );
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// `WorkspaceSettingsList.tsx`: the active workspace, a choice among the registered ones, and the way to the
    /// Manage Workspaces window. Switching shows the popup until the new workspace is loaded.
    fn workspace_select(&self, t: Translator, cx: &mut Context<Self>) -> AnyElement {
        // Workspace paths are never empty, so the empty value cannot collide with a workspace.
        const MANAGE: &str = "";
        let Some(workspaces) = self.workspaces.clone() else {
            return div().into_any_element();
        };
        let state = workspaces.read(cx);
        let mut options: Vec<SelectOption<String>> = state
            .items
            .iter()
            .map(|item| {
                SelectOption::new(
                    item.path.clone(),
                    if item.missing {
                        format!("{} ({})", item.name, t.t("workspace.missing"))
                    } else {
                        item.name.clone()
                    },
                )
                .disabled(item.missing)
            })
            .collect();
        options.push(SelectOption::new(
            MANAGE.to_string(),
            t.t("workspace.manageMenu"),
        ));
        let active = state
            .active()
            .map_or(MANAGE.to_string(), |item| item.path.clone());
        let switching = state.switching.clone();
        stack(cx)
            .child(Field::new(
                t.t("workspace.activeLabel"),
                Select::new("general-workspace", options, active).on_change(move |path, _, cx| {
                    if path.is_empty() {
                        workspaces.update(cx, |workspaces, cx| workspaces.manage(cx));
                    } else {
                        workspaces.update(cx, |workspaces, cx| workspaces.switch(&path, cx));
                    }
                }),
            ))
            .children(switching.map(|name| {
                BusyDialog::new(
                    "general-workspace-switching",
                    t.format("workspace.switching", &[("name", &name)]),
                )
            }))
            .into_any_element()
    }

    fn copyright_settings(
        &mut self,
        general: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        use super::rows;

        let t = *cx.global::<Translator>();
        let license_label = t.t("settings.copyright.license");
        let license = self.field_state(
            "general-ccli-license",
            general["ccliLicenseNumber"].as_str().unwrap_or_default(),
            window,
            cx,
            std::rc::Rc::new(|view, value, cx| {
                view.patch_general(json!({ "ccliLicenseNumber": value.trim() }), cx)
            }),
            false,
        );
        let options = [
            ("first", "settings.copyright.first"),
            ("last", "settings.copyright.last"),
            ("first-and-last", "settings.copyright.firstAndLast"),
            ("all", "settings.copyright.all"),
        ]
        .into_iter()
        .map(|(value, label)| SelectOption::new(value.to_owned(), t.t(label)))
        .collect();
        let placement = Select::new(
            "general-ccli-placement",
            options,
            general["ccliDisplayLocation"]
                .as_str()
                .unwrap_or("first")
                .to_owned(),
        )
        .label(t.t("settings.copyright.placement"))
        .on_change({
            let view = cx.weak_entity();
            move |value, _, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.patch_general(json!({ "ccliDisplayLocation": value }), cx)
                });
            }
        });
        let toggle = ToggleSwitch::new(
            "general-ccli-enabled",
            t.t("settings.copyright.enabled"),
            general["ccliDisplayEnabled"] != false,
        )
        .bare()
        .on_change({
            let view = cx.weak_entity();
            move |enabled, _, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.patch_general(json!({ "ccliDisplayEnabled": enabled }), cx)
                });
            }
        });
        let edit = ActionButton::new("general-ccli-layout", t.t("settings.copyright.editLayout"))
            .variant(ButtonVariant::Secondary)
            .compact()
            .on_click(|_, _, cx| {
                let Some(main) = cx.try_global::<crate::automation::inputs::Commands>() else {
                    return;
                };
                let commands = main.commands.clone();
                let _ = main.window.update(cx, |_, window, cx| {
                    if commands.run("open-ccli", false, window, cx) {
                        window.activate_window();
                    }
                });
            });
        stack(cx)
            .child(heading(t.t("settings.copyright.title"), cx))
            .child(rows::group(
                [
                    rows::setting_row(
                        t.t("settings.copyright.enabled"),
                        None,
                        div()
                            .debug_selector(|| "general-ccli-enabled".into())
                            .child(toggle),
                        cx,
                    ),
                    rows::setting_field_row(
                        "general-ccli-placement-field",
                        t.t("settings.copyright.placement"),
                        placement,
                        cx,
                    ),
                    rows::setting_field_row(
                        "general-ccli-license",
                        license_label.clone(),
                        TextInput::new("ccli-license-input", &license).label(license_label),
                        cx,
                    ),
                    rows::setting_row(t.t("settings.copyright.layout"), None, edit, cx),
                ],
                cx,
            ))
    }

    pub(super) fn general_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let settings = self.settings(cx);
        let general = &settings["generalSettings"];
        let text = |key: &str| general[key].as_str().unwrap_or("").to_string();
        let flag = |key: &str| general[key] == json!(true);
        let weak = cx.weak_entity();
        let (language_weak, playlist_weak) = (weak.clone(), weak.clone());
        let mut panel = stack(cx)
            .id("settings-general")
            .child(heading(t.t("settings.general.title"), cx))
            .child(heading(t.t("settings.general.workspace"), cx))
            .child(self.workspace_select(t, cx))
            .children(
                self.workspaces
                    .as_ref()
                    .and_then(|workspaces| workspaces.read(cx).error.clone())
                    .map(|error| muted(error, cx)),
            )
            .child(
                div()
                    .debug_selector(|| "general-continuous-playlist".to_string())
                    .child(
                        CheckboxField::new(
                            "general-continuous-playlist",
                            t.t("settings.general.continuousPlaylist"),
                            flag("useContinuousPlaylist"),
                        )
                        .label_style(cx.theme().metrics.font_sm, gpui::FontWeight::SEMIBOLD)
                        .on_change(move |checked, _, cx| {
                            playlist_weak
                                .update(cx, |view, cx| {
                                    view.patch_general(
                                        json!({ "useContinuousPlaylist": checked }),
                                        cx,
                                    )
                                })
                                .ok();
                        }),
                    ),
            )
            .child(Field::new(
                t.t("settings.general.language"),
                Select::new(
                    "general-language",
                    vec![
                        SelectOption::new("system".to_string(), t.t("settings.language.system")),
                        SelectOption::new("en".to_string(), t.t("settings.language.english")),
                        SelectOption::new("nl".to_string(), t.t("settings.language.dutch")),
                    ],
                    text("appLanguage"),
                )
                .on_change(move |value, _, cx| {
                    language_weak
                        .update(cx, |view, cx| {
                            view.patch_general(json!({ "appLanguage": value }), cx)
                        })
                        .ok();
                }),
            ))
            .child(self.copyright_settings(general, window, cx))
            .child(heading(t.t("settings.general.system"), cx));
        for name in DESKTOP_SETTINGS {
            let weak = weak.clone();
            panel = panel.child(
                ToggleSwitch::new(
                    SharedString::from(format!("general-{name}")),
                    t.t(&format!("settings.general.{name}")),
                    flag(name),
                )
                .label_size(cx.theme().metrics.font_lg)
                .disabled(self.general.saving_desktop)
                .on_change(move |enabled, _, cx| {
                    weak.update(cx, |view, cx| view.set_desktop(name, enabled, cx))
                        .ok();
                }),
            );
        }
        let warning = cx.theme().colors.warning;
        let reports = crate::error_reports::configured().then(|| {
            ToggleSwitch::new(
                "general-errorReports",
                t.t("settings.general.errorReports"),
                flag("errorReports"),
            )
            .label_size(cx.theme().metrics.font_lg)
            .on_change(move |enabled, _, cx| {
                weak.update(cx, |view, cx| {
                    view.patch_general(json!({ "errorReports": enabled }), cx)
                })
                .ok();
            })
        });
        panel
            .children(reports)
            .children(self.general.desktop_error.clone().map(|error| {
                gpui::div()
                    .id("general-desktop-error")
                    .text_color(warning)
                    .child(error)
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(cx.theme().metrics.control_gap)
                    .child(self.external_link(
                        "general-privacy",
                        "legal.privacy",
                        super::PRIVACY_URL,
                        cx,
                    ))
                    .child(self.external_link(
                        "general-terms",
                        "legal.terms",
                        super::TERMS_URL,
                        cx,
                    )),
            )
            .into_any_element()
    }
}
