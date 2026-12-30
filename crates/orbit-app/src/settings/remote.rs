//! `RemoteSettingsPanel.tsx` and `use-remote-network-address.ts`. `updateRemoteSettings` merges the patch into the
//! saved remote settings and saves; the host validates ports and passwords.

use gpui::{div, prelude::*, AnyElement, Context, Window};
use orbit_ui::controls::{ActionButton, ButtonVariant, Disclosure, ToggleSwitch};
use orbit_ui::{ActiveTheme, Translator};
use qrcodegen::{QrCode, QrCodeEcc};
use serde_json::{json, Value};
use std::rc::Rc;

use super::persist::save_payload;
use super::ui::muted;
use super::view::SettingsView;

#[derive(Default)]
pub struct Remote {
    pub address: Option<Result<String, String>>,
    pub requested: bool,
    /// The name and address of each connected network adapter.
    pub adapters: Option<Result<Vec<(String, String)>, String>>,
    pub adapters_requested: bool,
    pub link_open: bool,
    qr: Option<(String, Rc<QrCode>)>,
}

impl Remote {
    fn browser_qr(&mut self, url: &str, cx: &gpui::App) -> AnyElement {
        let code = match &self.qr {
            Some((cached, code)) if cached == url => Rc::clone(code),
            _ => match QrCode::encode_text(url, QrCodeEcc::Medium) {
                Ok(code) => {
                    let code = Rc::new(code);
                    self.qr = Some((url.to_owned(), Rc::clone(&code)));
                    code
                }
                Err(_) => {
                    return muted(
                        cx.global::<Translator>()
                            .t("settings.remote.browser.qrError"),
                        cx,
                    )
                    .into_any_element()
                }
            },
        };
        let [dark, light] = orbit_ui::theme::QR_COLORS;
        let module = gpui::px(4.);
        let quiet_zone = 4;
        let side = module * (code.size() + 2 * quiet_zone) as f32;
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                window.paint_quad(gpui::fill(bounds, light));
                for y in 0..code.size() {
                    for x in 0..code.size() {
                        if code.get_module(x, y) {
                            let origin = bounds.origin
                                + gpui::point(
                                    module * (x + quiet_zone) as f32,
                                    module * (y + quiet_zone) as f32,
                                );
                            window.paint_quad(gpui::fill(
                                gpui::Bounds::new(origin, gpui::size(module, module)),
                                dark,
                            ));
                        }
                    }
                }
            },
        )
        .size(side)
        .flex_none()
        .into_any_element()
    }
}

/// The ports `PortInput` accepts.
pub fn valid_port(text: &str) -> Option<u16> {
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|port| (1024..=65535).contains(port))
        .map(|port| port as u16)
}

impl SettingsView {
    pub(super) fn patch_remote(&mut self, patch: Value, cx: &mut Context<Self>) {
        let settings = self.settings(cx);
        let mut remote = settings["remoteSettings"].clone();
        if let (Some(target), Some(patch)) = (remote.as_object_mut(), patch.as_object()) {
            target.extend(patch.clone());
        }
        self.save(save_payload(&settings, &[("remoteSettings", remote)]), cx);
    }

    #[cfg_attr(test, allow(dead_code))]
    pub(super) fn load_remote_address(&mut self, cx: &mut Context<Self>) {
        if self.remote.requested {
            return;
        }
        self.remote.requested = true;
        self.host_call(
            "getRemoteNetworkAddress",
            Vec::new(),
            cx,
            |view, result, cx| {
                view.remote.address = Some(result.and_then(|address| {
                    address
                        .as_str()
                        .map(str::to_string)
                        .ok_or_else(|| "The network address is not text.".to_string())
                }));
                cx.notify();
            },
        );
    }

    #[cfg_attr(test, allow(dead_code))]
    pub(super) fn load_network_adapters(&mut self, cx: &mut Context<Self>) {
        if self.remote.adapters_requested {
            return;
        }
        self.remote.adapters_requested = true;
        self.host_call(
            "getNetworkAdapterAddresses",
            Vec::new(),
            cx,
            |view, result, cx| {
                view.remote.adapters = Some(result.and_then(|adapters| {
                    adapters
                        .as_array()
                        .and_then(|adapters| {
                            adapters
                                .iter()
                                .map(|adapter| {
                                    Some((
                                        adapter["name"].as_str()?.to_string(),
                                        adapter["address"].as_str()?.to_string(),
                                    ))
                                })
                                .collect()
                        })
                        .ok_or_else(|| "The network adapters are not valid.".to_string())
                }));
                cx.notify();
            },
        );
    }

    pub(super) fn remote_toggle(
        &self,
        id: &'static str,
        label: String,
        checked: bool,
        field: &'static str,
        cx: &mut Context<Self>,
    ) -> ToggleSwitch {
        let weak = cx.weak_entity();
        ToggleSwitch::new(id, label, checked).on_change(move |value, _, cx| {
            weak.update(cx, |view, cx| {
                view.patch_remote(json!({ field: value }), cx)
            })
            .ok();
        })
    }

    fn browser_remote(&mut self, remote: &Value, cx: &mut Context<Self>) -> gpui::Div {
        let t = *cx.global::<Translator>();
        let metrics = cx.theme().metrics;
        let port = valid_port(&remote["port"].to_string());
        let ready = remote["enabled"] == true
            && remote["proPresenterEnabled"] == true
            && remote["password"].as_str().is_some_and(|s| !s.is_empty())
            && port.is_some();
        let open = ActionButton::new("remote-open-browser", t.t("settings.remote.browser.open"))
            .variant(ButtonVariant::Secondary)
            .disabled(!ready)
            .on_click(cx.listener(move |view, _, _, cx| {
                if let Some(port) = port {
                    view.host_call(
                        "openExternalUrl",
                        vec![json!(format!("http://127.0.0.1:{port}/"))],
                        cx,
                        |view, result, cx| {
                            if let Err(error) = result {
                                view.fail(error, cx);
                            }
                        },
                    );
                }
            }));
        let mut qr = None;
        let controls = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(metrics.space_sm)
            .child(div().flex().items_center().child(open))
            .when(ready, |row| {
                let address = match (&self.remote.address, port) {
                    (Some(Ok(ip)), Some(port)) => {
                        let url = format!("http://{ip}:{port}/");
                        qr = Some(self.remote.browser_qr(&url, cx));
                        url
                    }
                    (None, _) => t.t("settings.remote.addressLoading"),
                    _ => t.t("settings.remote.addressUnavailable"),
                };
                row.child(div().text_size(metrics.font_sm).child(address))
            })
            .child(muted(
                t.t(if qr.is_some() {
                    "settings.remote.browser.sharedHelp"
                } else if ready {
                    "settings.remote.browser.login"
                } else {
                    "settings.remote.browser.setup"
                }),
                cx,
            ));
        div()
            .flex()
            .items_center()
            .gap(metrics.space_md)
            .child(controls)
            .children(qr)
    }

    pub(super) fn remote_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        #[cfg(not(test))]
        self.load_remote_address(cx);
        let t = *cx.global::<Translator>();
        let settings = self.settings(cx);
        let remote = settings["remoteSettings"].clone();
        let text = |key: &str| remote[key].as_str().unwrap_or("").to_string();
        let enabled = remote["enabled"] == json!(true);
        let address = match &self.remote.address {
            Some(Ok(address)) => address.clone(),
            Some(Err(_)) => t.t("settings.remote.addressUnavailable"),
            None => t.t("settings.remote.addressLoading"),
        };
        let toggle = self.remote_toggle(
            "remote-enabled",
            t.t("settings.remote.networkEnabled"),
            enabled,
            "enabled",
            cx,
        );
        self.inputs.2 = !enabled;
        let name = self.text_control(
            "remote-network-name",
            &text("networkName"),
            window,
            cx,
            |view, name, cx| {
                if name.chars().count() <= 63 {
                    view.patch_remote(json!({ "networkName": name }), cx);
                }
            },
        );
        let port = self.number_control(
            "remote-port",
            &remote["port"].to_string(),
            (1024., 65535.),
            1.,
            window,
            cx,
            |view, text, cx| {
                if let Some(port) = valid_port(&text) {
                    view.patch_remote(json!({ "port": port }), cx);
                }
            },
        );
        let pro_password = self.password_control(
            "remote-pro-password",
            t.t("settings.remote.proPresenter.remotePassword"),
            &text("password"),
            window,
            cx,
            |view, password, cx| view.patch_remote(json!({ "password": password }), cx),
        );
        let stage_password = self.password_control(
            "remote-stage-password",
            t.t("settings.remote.proPresenter.stagePassword"),
            &text("proPresenterStagePassword"),
            window,
            cx,
            |view, password, cx| {
                view.patch_remote(json!({ "proPresenterStagePassword": password }), cx)
            },
        );
        let tcp_port = self.number_control(
            "remote-tcp-port",
            &remote["tcpPort"].to_string(),
            (1024., 65535.),
            1.,
            window,
            cx,
            |view, text, cx| {
                if let Some(port) = valid_port(&text) {
                    view.patch_remote(json!({ "tcpPort": port }), cx);
                }
            },
        );
        self.inputs.2 = false;
        let link = if self.remote.link_open {
            self.network_link_section(window, cx)
        } else {
            div().into_any_element()
        };
        let link_weak = cx.weak_entity();
        let pro_toggle = self
            .remote_toggle(
                "remote-pro-enabled",
                t.t("settings.remote.proPresenter.enabled"),
                remote["proPresenterEnabled"] == json!(true),
                "proPresenterEnabled",
                cx,
            )
            .disabled(!enabled);
        let stage_toggle = self
            .remote_toggle(
                "remote-stage-enabled",
                t.t("settings.remote.stage.enabled"),
                remote["stageEnabled"] == json!(true),
                "stageEnabled",
                cx,
            )
            .disabled(!enabled);
        let tcp_toggle = self
            .remote_toggle(
                "remote-tcp-enabled",
                t.t("settings.remote.tcp.enabled"),
                remote["tcpEnabled"] == json!(true),
                "tcpEnabled",
                cx,
            )
            .disabled(!enabled);
        let theme = *cx.theme();
        let panel = |children: Vec<AnyElement>| {
            div()
                .flex()
                .flex_col()
                .rounded(theme.metrics.radius_sm)
                .bg(theme.colors.panel_bg_strong)
                .children(children)
        };
        let settings_row = |id: &'static str, label: String, control: AnyElement, first: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_between()
                .gap(theme.metrics.space_md)
                .min_h(gpui::px(44.))
                .px(theme.metrics.space_md)
                .py(theme.metrics.space_sm)
                .text_size(theme.metrics.font_sm)
                .when(!first, |this| {
                    this.border_t_1().border_color(theme.colors.border)
                })
                .child(div().flex_1().min_w_0().child(label))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .w(gpui::px(220.))
                        .min_w(gpui::px(120.))
                        .child(control),
                )
                .into_any_element()
        };
        let app_row = |label: String,
                       field_label: String,
                       control: AnyElement,
                       control_width: gpui::Pixels,
                       toggle: ToggleSwitch| {
            div()
                .flex()
                .items_center()
                .gap(theme.metrics.space_sm)
                .rounded(theme.metrics.radius_sm)
                .bg(theme.colors.panel_bg_strong)
                .px(theme.metrics.space_md)
                .py(theme.metrics.space_sm)
                .text_size(theme.metrics.font_sm)
                .child(div().flex_1().min_w_0().child(label))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(theme.metrics.space_sm)
                        .w(control_width)
                        .child(div().flex_none().child(field_label))
                        .child(div().flex_1().min_w_0().child(control)),
                )
                .child(toggle.bare())
        };
        let section = |heading: AnyElement, row: gpui::Div| {
            div()
                .flex()
                .flex_col()
                .gap(theme.metrics.space_sm)
                .child(heading)
                .child(row)
        };
        let h4 = |label: String| {
            div()
                .text_size(theme.metrics.font_lg)
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme.colors.text_strong)
                .child(label)
                .into_any_element()
        };
        let network_rows = vec![
            settings_row(
                "remote-network-enabled-row",
                t.t("settings.remote.networkEnabled"),
                toggle.bare().into_any_element(),
                true,
            ),
            div()
                .border_t_1()
                .border_color(theme.colors.border)
                .when(!enabled, |this| this.opacity(0.5))
                .child(settings_row(
                    "remote-name-row",
                    t.t("settings.remote.networkName"),
                    name,
                    true,
                ))
                .child(settings_row(
                    "remote-address-row",
                    t.t("settings.remote.address"),
                    div().id("remote-address").child(address).into_any_element(),
                    false,
                ))
                .child(settings_row(
                    "remote-port-row",
                    t.t("settings.remote.port"),
                    div().w(gpui::px(96.)).child(port).into_any_element(),
                    false,
                ))
                .into_any_element(),
        ];
        div()
            .id("settings-remote")
            .flex()
            .flex_col()
            .gap(theme.metrics.panel_gap)
            .child(
                div()
                    .text_size(theme.metrics.font_xl)
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme.colors.text_strong)
                    .child(t.t("settings.remote.title")),
            )
            .children(settings["networkError"].as_str().map(|error| {
                div()
                    .text_color(theme.colors.warning)
                    .child(t.format("settings.remote.startError", &[("error", error)]))
            }))
            .child(panel(network_rows))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme.metrics.space_lg)
                    .when(!enabled, |this| this.opacity(0.5))
                    .child(
                        div()
                            .rounded(theme.metrics.radius_sm)
                            .bg(theme.colors.panel_bg_strong)
                            .p(theme.metrics.space_md)
                            .child(
                                Disclosure::new(
                                    "remote-network-link",
                                    t.t("networkLink.title"),
                                    self.remote.link_open,
                                )
                                .on_toggle(move |open, _, cx| {
                                    link_weak
                                        .update(cx, |view, cx| {
                                            view.remote.link_open = open;
                                            cx.notify();
                                        })
                                        .ok();
                                })
                                .child(link),
                            ),
                    )
                    .child(section(
                        h4(t.t("settings.remote.proPresenter.title")),
                        app_row(
                            t.t("settings.remote.enable"),
                            t.t("settings.remote.password"),
                            pro_password,
                            gpui::px(310.),
                            pro_toggle,
                        ),
                    ))
                    .child(section(
                        h4(t.t("settings.remote.browser.title")),
                        self.browser_remote(&remote, cx),
                    ))
                    .child(
                        section(
                            h4(t.t("settings.remote.stage.title")),
                            app_row(
                                t.t("settings.remote.enable"),
                                t.t("settings.remote.password"),
                                stage_password,
                                gpui::px(310.),
                                stage_toggle,
                            ),
                        )
                        .child(muted(t.t("settings.remote.proPresenter.description"), cx)),
                    )
                    .child(section(
                        h4(t.t("settings.remote.tcp.title")),
                        app_row(
                            t.t("settings.remote.enable"),
                            t.t("settings.remote.port"),
                            tcp_port,
                            gpui::px(160.),
                            tcp_toggle,
                        ),
                    ))
                    .child(muted(t.t("settings.remote.tcp.help"), cx)),
            )
            .into_any_element()
    }
}
