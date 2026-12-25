//! A name edited in place of its label. Enter and leaving the field save, Escape cancels.

use gpui::{div, prelude::*, AnyElement, Context, Entity, SharedString, Subscription, Window};
use orbit_ui::controls::{input_state, InputEvent, InputState, TextInput};
use orbit_ui::Translator;

/// Where a view keeps its open name field.
type Slot<V> = fn(&mut V) -> &mut Option<InlineName>;

pub(crate) struct InlineName {
    pub id: String,
    input: Entity<InputState>,
    centered: bool,
    _subscription: Subscription,
}

impl InlineName {
    /// Opens the field with the title selected. `commit` runs only for a new, non-empty name.
    pub fn start<V: 'static>(
        view: &mut V,
        slot: Slot<V>,
        (id, title): (&str, &str),
        centered: bool,
        commit: impl Fn(&mut V, &str, String, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let input = input_state(title.to_owned(), window, cx);
        let initial = title.to_owned();
        let subscription = cx.subscribe_in(
            &input,
            window,
            move |view, input, event: &InputEvent, _, cx| {
                if !matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    return;
                }
                let Some(rename) = slot(view).take_if(|rename| &rename.input == input) else {
                    return;
                };
                let name = input.read(cx).value().trim().to_owned();
                if !name.is_empty() && name != initial {
                    commit(view, &rename.id, name, cx);
                }
                cx.notify();
            },
        );
        *slot(view) = Some(Self {
            id: id.to_owned(),
            input: input.clone(),
            centered,
            _subscription: subscription,
        });
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        cx.notify();
    }

    pub fn field<V: 'static>(&self, slot: Slot<V>, cx: &Context<V>) -> AnyElement {
        crate::settings::rows::blur_on_outside(
            div().id(SharedString::from(format!("inline-name-{}", self.id))),
            &self.input,
        )
        .w_full()
        .min_w_0()
        .when(self.centered, |field| field.text_center())
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .capture_key_down(cx.listener(move |view, event: &gpui::KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" {
                *slot(view) = None;
                cx.stop_propagation();
                cx.notify();
            }
        }))
        .child(
            TextInput::new("inline-name-input", &self.input)
                .label(cx.global::<Translator>().t("common.rename"))
                .inline_rename(),
        )
        .into_any_element()
    }
}
