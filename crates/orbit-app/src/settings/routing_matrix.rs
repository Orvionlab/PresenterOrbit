use std::rc::Rc;

use gpui::{div, prelude::*, AnyElement, App, SharedString, Window};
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
    /// Fields beside the Auto button.
    pub controls: Vec<AnyElement>,
    /// Buttons between the label and the routes of each source, the same number for every source.
    pub source_controls: Vec<Vec<AnyElement>>,
    /// Rows of buttons under the destination headings, one button per destination.
    pub destination_controls: Vec<Vec<AnyElement>>,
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
        let button = |width| {
            move |control| {
                div()
                    .flex_none()
                    .w(width)
                    .flex()
                    .justify_center()
                    .child(control)
            }
        };
        let source_button = cell - theme.metrics.space_xs;
        let source_buttons = self.source_controls.first().map_or(0, Vec::len);
        let spacers = move || (0..source_buttons).map(move |_| div().flex_none().w(source_button));
        let label_width = theme.metrics.control_height * if source_buttons > 0 { 3.5 } else { 4.5 };
        let auto = cx.global::<Translator>().t("capture.routingAuto");
        let auto_id = SharedString::from(format!("{}-auto", self.id.trim_end_matches("-matrix")));
        let row = || div().flex().items_center().gap(theme.metrics.space_xs);
        let on_cell = Rc::new(on_cell);
        let mut source_controls = self.source_controls.into_iter();
        let header = row()
            .child(
                div()
                    .w(label_width)
                    .flex_none()
                    .child(self.destination_label.clone()),
            )
            .children(spacers())
            .children(self.destinations.iter().map(|destination| {
                div()
                    .flex_none()
                    .w(cell)
                    .text_center()
                    .child(destination.clone())
            }));
        let destination_controls = self.destination_controls.into_iter().map(|controls| {
            row()
                .child(div().flex_none().w(label_width))
                .children(spacers())
                .children(controls.into_iter().map(button(cell)))
        });
        let rows = self.sources.into_iter().zip(self.selected).enumerate().map(
            |(source, (label, selected))| {
                row()
                    .child(div().flex_none().w(label_width).child(label.clone()))
                    .children(
                        source_controls
                            .next()
                            .into_iter()
                            .flatten()
                            .map(button(source_button)),
                    )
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
                row()
                    .items_end()
                    .gap(theme.metrics.control_gap)
                    .children(self.controls)
                    .child(
                        ActionButton::new(auto_id, auto)
                            .compact()
                            .selected(self.auto)
                            .variant(ButtonVariant::Secondary)
                            .on_click(move |_, _, cx| on_auto(cx)),
                    ),
            )
            .child(header)
            .children(destination_controls)
            .children(rows)
    }
}
