use gpui::{div, AnyElement, ClipboardItem, Context, IntoElement, ParentElement, Styled, Window};
use orbit_ui::controls::{ActionButton, ButtonVariant};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::json;

use super::{rows, ui, SettingsView};

impl SettingsView {
    pub(super) fn mcp_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let settings = self.settings(cx);
        let remote = &settings["remoteSettings"];
        let password = self.password_control(
            "mcp-password",
            t.t("settings.remote.password"),
            remote["mcpPassword"].as_str().unwrap_or_default(),
            window,
            cx,
            |view, password, cx| view.patch_remote(json!({ "mcpPassword": password }), cx),
        );
        let toggle = |id: &'static str, label, field: &'static str| {
            let weak = cx.weak_entity();
            rows::toggle_row(
                id,
                t.t(label),
                None,
                remote[field] == true,
                move |value, _, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.patch_remote(json!({field: value}), cx);
                    });
                },
                cx,
            )
        };
        rows::column(cx)
            .child(ui::title(t.t("settings.remote.mcp.title"), cx))
            .children(settings["localMcpError"].as_str().map(|error| {
                div()
                    .text_color(cx.theme().colors.warning)
                    .child(t.format("settings.remote.mcp.startError", &[("error", error)]))
            }))
            .child(rows::group(
                [
                    toggle("mcp-enabled", "settings.remote.mcp.enabled", "mcpEnabled"),
                    rows::setting_field_row(
                        "mcp-password-field",
                        t.t("settings.remote.password"),
                        password,
                        cx,
                    ),
                ],
                cx,
            ))
            .child(ui::subheading(t.t("settings.remote.mcp.permissions"), cx))
            .child(rows::group(
                [
                    toggle(
                        "mcp-read-status",
                        "settings.remote.mcp.readStatus",
                        "mcpReadStatus",
                    ),
                    toggle(
                        "mcp-read-catalog",
                        "settings.remote.mcp.readCatalog",
                        "mcpReadCatalog",
                    ),
                    toggle(
                        "mcp-create-presentations",
                        "settings.remote.mcp.createPresentations",
                        "mcpCreatePresentations",
                    ),
                    toggle(
                        "mcp-manage-playlists",
                        "settings.remote.mcp.managePlaylists",
                        "mcpManagePlaylists",
                    ),
                    toggle(
                        "mcp-edit-content",
                        "settings.remote.mcp.editContent",
                        "mcpEditContent",
                    ),
                    toggle(
                        "mcp-control-live",
                        "settings.remote.mcp.controlLive",
                        "mcpControlLive",
                    ),
                    toggle(
                        "mcp-configure-outputs",
                        "settings.remote.mcp.configureOutputs",
                        "mcpConfigureOutputs",
                    ),
                ],
                cx,
            ))
            .child(mcp_setup(&t, self.runtime.host.path().app_data_dir(), cx))
            .into_any_element()
    }
}

fn mcp_setup(
    t: &Translator,
    directory: Result<std::path::PathBuf, String>,
    cx: &gpui::App,
) -> gpui::Div {
    let executable = if cfg!(debug_assertions) {
        std::env::var_os("PRESENTER_ORBIT_DEV_MCP_EXECUTABLE").map(std::path::PathBuf::from)
    } else {
        None
    }
    .or_else(|| {
        let name = if cfg!(windows) {
            "orbit-mcp.exe"
        } else if cfg!(debug_assertions) {
            "orbit-mcp"
        } else {
            "Presenter Orbit - MCP bridge"
        };
        std::env::current_exe()
            .ok()
            .map(|path| path.with_file_name(name))
    });
    let app_image = cfg!(target_os = "linux")
        .then(|| std::env::var_os("APPIMAGE").map(std::path::PathBuf::from))
        .flatten();
    let flag = if app_image.is_some() { " --mcp" } else { "" };
    let executable = app_image.or(executable);
    let (Some(path), Some(directory)) = (
        executable.as_deref().and_then(std::path::Path::to_str),
        directory.as_deref().ok().and_then(std::path::Path::to_str),
    ) else {
        return ui::stack(cx).child(ui::muted(t.t("settings.remote.mcp.pathError"), cx));
    };
    let prompt = t
        .t("settings.remote.mcp.passwordPrompt")
        .replace('\'', "''");
    let password =
        format!("(\"PRESENTER_ORBIT_MCP_PASSWORD=\" + (Read-Host -MaskInput '{prompt}'))");
    let launch = format!(
        "-- '{}'{} --data-dir '{}'",
        path.replace('\'', "''"),
        flag,
        directory.replace('\'', "''")
    );
    let codex = format!("codex mcp add presenter_orbit --env {password} {launch}");
    let claude = format!(
        "claude mcp add --transport stdio --scope user presenter_orbit --env {password} {launch}"
    );
    let copy = |id, value: String| {
        ActionButton::new(id, t.t("settings.remote.mcp.copyCommand"))
            .variant(ButtonVariant::Secondary)
            .compact()
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(value.clone()))
            })
    };
    ui::stack(cx)
        .child(ui::subheading(t.t("settings.remote.mcp.setup"), cx))
        .child(ui::muted(t.t("settings.remote.mcp.setupIntro"), cx))
        .child(rows::group(
            [
                rows::setting_row(
                    "Claude Code",
                    Some(t.t("settings.remote.mcp.setupClaude").into()),
                    copy("mcp-copy-claude", claude),
                    cx,
                ),
                rows::setting_row(
                    "Codex",
                    Some(t.t("settings.remote.mcp.setupCodex").into()),
                    copy("mcp-copy-codex", codex),
                    cx,
                ),
            ],
            cx,
        ))
        .child(ui::muted(t.t("settings.remote.mcp.setupVerify"), cx))
}
