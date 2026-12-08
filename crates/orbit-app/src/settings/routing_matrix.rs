use std::rc::Rc;

use gpui::{div, prelude::*, App, SharedString, Window};
use orbit_ui::controls::{ActionButton, ButtonVariant, CheckboxField};
use orbit_ui::{ActiveTheme, Translator};

pub(crate) struct RoutingMatrix {
    pub id: &'static str,
    pub cell_id: &'static str,
    pub destination_label: String,
    pub destinations: Vec<String>,
    pub sources: Vec<String>,
    pub selected: Vec<Vec<bool>>,
    pub auto: bool,
}

impl RoutingMatrix {
    pub fn render(
        self,
        on_auto: impl Fn(&mut App) + 'static,
        on_cell: impl Fn(usize, usize, &mut App) + 'static,
        cx: &App,
    ) -> impl IntoElement {
        let theme = *cx.theme();
        let cell = theme.metrics.control_height_compact;
        let label_width = theme.metrics.control_height * 4.5;
        let auto = cx.global::<Translator>().t("capture.routingAuto");
        let auto_id = SharedString::from(format!("{}-auto", self.id.trim_end_matches("-matrix")));
        let row = || div().flex().items_center().gap(theme.metrics.space_xs);
        let on_cell = Rc::new(on_cell);
        let header = row()
            .child(
                div()
                    .w(label_width)
                    .flex_none()
                    .child(self.destination_label.clone()),
            )
            .children(self.destinations.iter().map(|destination| {
                div()
                    .flex_none()
                    .w(cell)
                    .text_center()
                    .child(destination.clone())
            }));
        let rows = self.sources.into_iter().zip(self.selected).enumerate().map(
            |(source, (label, selected))| {
                row()
                    .child(div().flex_none().w(label_width).child(label.clone()))
                    .children(self.destinations.iter().zip(selected).enumerate().map(
                        |(destination, (heading, checked))| {
                            let selector = format!("{}-{destination}-{}", self.cell_id, source + 1);
                            let callback = on_cell.clone();
                            div()
                                .id(SharedString::from(selector.clone()))
                                .debug_selector(move || selector.clone())
                                .flex_none()
                                .flex()
                                .justify_center()
                                .w(cell)
                                .child(
                                    CheckboxField::new(
                                        "route",
                                        format!("{label} → {} {heading}", self.destination_label),
                                        checked,
                                    )
                                    .bare()
                                    .on_change(
                                        move |_, _: &mut Window, cx| {
                                            callback(source, destination, cx)
                                        },
                                    ),
                                )
                        },
                    ))
            },
        );
        div()
            .id(self.id)
            .debug_selector(move || self.id.into())
            .flex()
            .flex_col()
            .gap(theme.metrics.space_xs)
            .max_h(theme.metrics.control_height * 12.)
            .max_w(theme.metrics.control_height * 21.)
            .overflow_scroll()
            .p(theme.metrics.panel_padding)
            .bg(theme.colors.popover_bg)
            .border_1()
            .border_color(theme.colors.border)
            .rounded(theme.metrics.radius_md)
            .shadow(theme.shadow_soft())
            .text_size(theme.metrics.font_sm)
            .child(
                row().child(
                    ActionButton::new(auto_id, auto)
                        .compact()
                        .selected(self.auto)
                        .variant(ButtonVariant::Secondary)
                        .on_click(move |_, _, cx| on_auto(cx)),
                ),
            )
            .child(header)
            .children(rows)
    }
}
