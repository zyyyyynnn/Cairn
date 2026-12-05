// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Shared surface for every modal alert: one fixed size, product footer and the optical footer
//! inset.
//!
//! Confirmation alerts hand their title and description to [`AlertDialog::title`] and
//! [`AlertDialog::description`], which own the dialog's accessible name and description. The
//! custom footer stays because it carries the product-specific optical inset: the lighter
//! neutral action sits behind a hairline of the surface color so its neutral fill reads flush
//! with the footer edge.

use crate::app::layout;
use crate::shell::accessibility;
use cairn_ui::brand::HAIRLINE;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::{AlertDialog, Cancel, Confirm, DialogEntrance, DialogFooter};
use gpui_kit::component::{ActiveTheme as _, Theme};
use gpui_kit::gpui::*;

pub(crate) fn top_offset(window: &Window) -> Pixels {
    top_offset_for_height(
        window.viewport_size().height,
        window.rem_size() * layout::DIALOG_SEAT_HEIGHT,
        window.rem_size() * layout::SPACE_24,
    )
}

pub(crate) fn top_offset_for_height(
    viewport_height: Pixels,
    dialog_height: Pixels,
    minimum: Pixels,
) -> Pixels {
    ((viewport_height - dialog_height) / 2.).max(minimum)
}

pub(crate) struct DialogActions {
    ok: SharedString,
    ok_variant: ButtonVariant,
    cancel: Option<SharedString>,
    key: DialogKey,
}

impl DialogActions {
    fn new(ok: impl Into<SharedString>, ok_variant: ButtonVariant, key: DialogKey) -> Self {
        Self {
            ok: ok.into(),
            ok_variant,
            cancel: None,
            key,
        }
    }

    fn with_cancel(mut self, cancel: impl Into<SharedString>) -> Self {
        self.cancel = Some(cancel.into());
        self
    }
}

pub(crate) fn alert_surface(
    alert: AlertDialog,
    window: &mut Window,
    cx: &mut App,
    surface: Hsla,
    actions: DialogActions,
) -> AlertDialog {
    let footer = dialog_footer(window, cx, surface, actions);
    alert
        .width(window.rem_size() * layout::DIALOG_WIDTH)
        .margin_top(top_offset(window))
        .bg(surface)
        .entrance(DialogEntrance::FadeSlide)
        .footer(footer)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DialogKey(usize);

impl DialogKey {
    fn next() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    fn element(self, role: &'static str) -> ElementId {
        ElementId::Name(format!("{role}-{}", self.0).into())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ConfirmationText {
    pub title: String,
    pub description: String,
    pub ok: String,
    pub cancel: String,
    key: DialogKey,
}

impl ConfirmationText {
    pub(crate) fn new(title: String, description: String, ok: String, cancel: String) -> Self {
        Self {
            title,
            description,
            ok,
            cancel,
            key: DialogKey::next(),
        }
    }
}

pub(crate) fn confirmation_alert(
    alert: AlertDialog,
    window: &mut Window,
    cx: &mut App,
    text: ConfirmationText,
) -> AlertDialog {
    confirmation_alert_with_variant(alert, window, cx, text, ButtonVariant::Danger)
}

pub(crate) fn confirmation_alert_with_variant(
    alert: AlertDialog,
    window: &mut Window,
    cx: &mut App,
    text: ConfirmationText,
    variant: ButtonVariant,
) -> AlertDialog {
    let surface = cairn_ui::theme::dialog_surface(cx.theme());
    let actions = DialogActions::new(text.ok, variant, text.key).with_cancel(text.cancel);
    alert_surface(
        alert.title(text.title).description(text.description),
        window,
        cx,
        surface,
        actions,
    )
}

fn dialog_footer(
    window: &mut Window,
    cx: &mut App,
    surface: Hsla,
    actions: DialogActions,
) -> impl IntoElement + use<> {
    let inset = {
        let theme = cx.theme();
        let cancel_fill = theme.tokens.button_secondary.color;
        if actions.cancel.is_some() {
            inset_target(action_fill(theme, actions.ok_variant), cancel_fill)
        } else {
            None
        }
    };

    let key = actions.key;
    let mut footer = DialogFooter::new();
    if let Some(cancel) = actions.cancel {
        let button = action_button(
            key.element("cairn-dialog-cancel"),
            cancel,
            ButtonVariant::Secondary,
            false,
            window,
            cx,
        );
        let inset = matches!(inset, Some(InsetTarget::Cancel));
        footer = footer.child(inset_action(button, inset, surface, cx));
    }
    let button = action_button(
        key.element("cairn-dialog-ok"),
        actions.ok,
        actions.ok_variant,
        true,
        window,
        cx,
    );
    let inset = matches!(inset, Some(InsetTarget::Ok));
    footer.child(inset_action(button, inset, surface, cx))
}

fn action_button(
    id: ElementId,
    label: SharedString,
    variant: ButtonVariant,
    confirm: bool,
    window: &mut Window,
    cx: &mut App,
) -> Button {
    let anchor = window
        .use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone();
    let dispatch = anchor.clone();
    Button::new(id)
        .label(label)
        .with_variant(variant)
        .track_focus(&anchor)
        .on_click(move |_, window, cx| {
            if confirm {
                dispatch.dispatch_action(&Confirm { secondary: false }, window, cx);
            } else {
                dispatch.dispatch_action(&Cancel, window, cx);
            }
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InsetTarget {
    Ok,
    Cancel,
}

fn action_fill(theme: &Theme, variant: ButtonVariant) -> Option<Hsla> {
    match variant {
        ButtonVariant::Primary => Some(theme.tokens.button_primary.color),
        ButtonVariant::Danger => Some(theme.tokens.button_danger.color),
        _ => None,
    }
}

fn inset_target(ok_fill: Option<Hsla>, cancel_fill: Hsla) -> Option<InsetTarget> {
    let ok = ok_fill?;
    let ok_neutral = ok.s <= f32::EPSILON;
    let cancel_neutral = cancel_fill.s <= f32::EPSILON;
    if ok_neutral && ok.l > cancel_fill.l {
        Some(InsetTarget::Ok)
    } else if cancel_neutral && cancel_fill.l > ok.l {
        Some(InsetTarget::Cancel)
    } else {
        None
    }
}

fn inset_action(button: Button, inset: bool, surface: Hsla, cx: &App) -> AnyElement {
    let button = button.into_any_element();
    if !inset {
        return button;
    }
    let radius = cx.theme().radius;
    div()
        .relative()
        .flex_none()
        .child(button)
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(radius)
                .border(HAIRLINE)
                .border_color(surface),
        )
        .into_any_element()
}

pub(crate) fn title(title: String, window: &Window) -> AnyElement {
    let color = window.text_style().color;
    accessibility::heading(div().id("dialog-title"), title.clone())
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .line_height(relative(1.25))
        .text_color(color)
        .child(title)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{InsetTarget, confirmation_alert, inset_target, top_offset_for_height};
    use crate::app::CairnApp;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::gpui::{
        AnyWindowHandle, App, AppContext as _, Entity, KeyDownEvent, KeyUpEvent, Keystroke,
        PlatformInput, Window, WindowOptions,
    };
    use gpui_kit::gpui::{Hsla, px};
    use std::cell::Cell;
    use std::rc::Rc;

    fn gray(l: f32) -> Hsla {
        Hsla {
            h: 0.,
            s: 0.,
            l,
            a: 1.,
        }
    }

    fn red(l: f32) -> Hsla {
        Hsla {
            h: 0.,
            s: 0.8,
            l,
            a: 1.,
        }
    }

    #[test]
    fn seat_top_offset_centers_and_clamps_to_margin() {
        assert_eq!(top_offset_for_height(px(800.), px(128.), px(24.)), px(336.));
        assert_eq!(top_offset_for_height(px(350.), px(128.), px(24.)), px(111.));
        assert_eq!(top_offset_for_height(px(100.), px(128.), px(24.)), px(24.));
    }

    #[test]
    fn the_lighter_neutral_action_takes_the_optical_inset() {
        assert_eq!(
            inset_target(Some(gray(0.98)), gray(0.227)),
            Some(InsetTarget::Ok)
        );
        assert_eq!(
            inset_target(Some(gray(0.09)), gray(0.898)),
            Some(InsetTarget::Cancel)
        );
        assert_eq!(inset_target(Some(red(0.6)), gray(0.227)), None);
        assert_eq!(
            inset_target(Some(red(0.6)), gray(0.898)),
            Some(InsetTarget::Cancel)
        );
        assert_eq!(inset_target(Some(gray(0.5)), gray(0.5)), None);
        assert_eq!(inset_target(None, gray(0.5)), None);
    }

    fn press(window: &mut Window, cx: &mut App, stroke: &'static str) {
        let keystroke = Keystroke::parse(stroke).expect("keystroke");
        window.dispatch_event(
            PlatformInput::KeyDown(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
    }

    fn open_confirmation(
        window: &mut Window,
        cx: &mut App,
        ok_hits: Rc<Cell<usize>>,
        cancel_hits: Rc<Cell<usize>>,
    ) {
        let text = super::ConfirmationText::new(
            "Delete report.txt".to_string(),
            "This item will be removed permanently.".to_string(),
            "Delete".to_string(),
            "Keep".to_string(),
        );
        window.open_alert_dialog(cx, move |alert, window, app| {
            confirmation_alert(alert, window, app, text.clone())
                .confirm()
                .on_ok({
                    let ok_hits = ok_hits.clone();
                    move |_, _, _| {
                        ok_hits.set(ok_hits.get() + 1);
                        true
                    }
                })
                .on_cancel({
                    let cancel_hits = cancel_hits.clone();
                    move |_, _, _| {
                        cancel_hits.set(cancel_hits.get() + 1);
                        true
                    }
                })
        });
    }

    fn with_dialog_app(test: impl FnOnce(&mut App, AnyWindowHandle, Entity<CairnApp>) + 'static) {
        crate::app::test_support::with_test_app(move |cx: &mut App| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            let (handle, app) = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    ..WindowOptions::default()
                },
                cx,
                |window, cx| cx.new(|cx| CairnApp::new(window, cx)),
            )
            .expect("test window opens");
            handle
                .update(cx, |_, window, cx| {
                    window.draw(cx).clear(cx);
                })
                .expect("initial frame draws");
            test(cx, handle, app);
            cx.quit();
        });
    }

    #[test]
    fn space_activates_the_first_dialog_control_and_focus_returns() {
        with_dialog_app(|cx, handle, app| {
            let ok_hits = Rc::new(Cell::new(0));
            let cancel_hits = Rc::new(Cell::new(0));
            handle
                .update(cx, |_, window, cx| {
                    open_confirmation(window, cx, ok_hits.clone(), cancel_hits.clone());
                    window.draw(cx).clear(cx);
                })
                .expect("dialog opens and draws");

            handle
                .update(cx, |_, window, cx| {
                    assert!(
                        !app.read(cx).query.search_focus.is_focused(window),
                        "opening a dialog moves focus into it"
                    );
                    press(window, cx, "space");
                    window.draw(cx).clear(cx);
                })
                .expect("space reaches the dialog");

            handle
                .update(cx, |_, window, cx| {
                    assert_eq!(
                        cancel_hits.get(),
                        1,
                        "Space activates the first control in the tab order, the Cancel button"
                    );
                    assert_eq!(ok_hits.get(), 0);
                    assert!(!window.has_active_dialog(cx), "cancel closes the dialog");
                    assert!(
                        app.read(cx).query.search_focus.is_focused(window),
                        "closing a dialog returns focus to what had it before"
                    );
                })
                .expect("focus assertions run");
        });
    }

    #[test]
    fn tab_moves_to_the_confirm_action_and_enter_confirms() {
        with_dialog_app(|cx, handle, app| {
            let ok_hits = Rc::new(Cell::new(0));
            let cancel_hits = Rc::new(Cell::new(0));
            handle
                .update(cx, |_, window, cx| {
                    open_confirmation(window, cx, ok_hits.clone(), cancel_hits.clone());
                    window.draw(cx).clear(cx);
                })
                .expect("dialog opens and draws");

            handle
                .update(cx, |_, window, cx| {
                    press(window, cx, "tab");
                    press(window, cx, "enter");
                    window.draw(cx).clear(cx);
                })
                .expect("tab and enter reach the dialog");

            handle
                .update(cx, |_, window, cx| {
                    assert_eq!(ok_hits.get(), 1, "Tab moves focus to the confirm action");
                    assert_eq!(cancel_hits.get(), 0);
                    assert!(!window.has_active_dialog(cx));
                    assert!(
                        app.read(cx).query.search_focus.is_focused(window),
                        "focus returns after confirming"
                    );
                })
                .expect("focus assertions run");
        });
    }

    #[test]
    fn shift_tab_wraps_to_the_confirm_action_inside_the_dialog() {
        with_dialog_app(|cx, handle, _app| {
            let ok_hits = Rc::new(Cell::new(0));
            let cancel_hits = Rc::new(Cell::new(0));
            handle
                .update(cx, |_, window, cx| {
                    open_confirmation(window, cx, ok_hits.clone(), cancel_hits.clone());
                    window.draw(cx).clear(cx);
                })
                .expect("dialog opens and draws");

            handle
                .update(cx, |_, window, cx| {
                    press(window, cx, "shift-tab");
                    press(window, cx, "enter");
                    window.draw(cx).clear(cx);
                })
                .expect("shift-tab and enter reach the dialog");

            handle
                .update(cx, |_, window, cx| {
                    assert_eq!(
                        ok_hits.get(),
                        1,
                        "Shift-Tab wraps backwards inside the dialog to the confirm action"
                    );
                    assert_eq!(cancel_hits.get(), 0);
                    assert!(!window.has_active_dialog(cx));
                })
                .expect("assertions run");
        });
    }

    #[test]
    fn space_activates_only_the_topmost_stacked_dialog_control() {
        with_dialog_app(|cx, handle, _app| {
            let first_cancel = Rc::new(Cell::new(0));
            let first_ok = Rc::new(Cell::new(0));
            let second_cancel = Rc::new(Cell::new(0));
            let second_ok = Rc::new(Cell::new(0));
            handle
                .update(cx, |_, window, cx| {
                    open_confirmation(window, cx, first_ok.clone(), first_cancel.clone());
                    open_confirmation(window, cx, second_ok.clone(), second_cancel.clone());
                    window.draw(cx).clear(cx);
                })
                .expect("both dialogs open and draw");

            handle
                .update(cx, |_, window, cx| {
                    window.draw(cx).clear(cx);
                    press(window, cx, "space");
                    window.draw(cx).clear(cx);
                })
                .expect("space reaches the top dialog");

            handle
                .update(cx, |_, window, cx| {
                    assert_eq!(
                        second_cancel.get(),
                        1,
                        "Space activates the top dialog's own Cancel control"
                    );
                    assert_eq!(first_cancel.get(), 0, "the dialog below keeps its focus");
                    assert_eq!(first_ok.get() + second_ok.get(), 0);
                    assert!(window.has_active_dialog(cx));
                })
                .expect("stacked assertions run");
        });
    }

    #[test]
    fn escape_closes_only_the_topmost_stacked_dialog() {
        with_dialog_app(|cx, handle, app| {
            let first_ok = Rc::new(Cell::new(0));
            let first_cancel = Rc::new(Cell::new(0));
            let second_ok = Rc::new(Cell::new(0));
            let second_cancel = Rc::new(Cell::new(0));
            handle
                .update(cx, |_, window, cx| {
                    open_confirmation(window, cx, first_ok.clone(), first_cancel.clone());
                    open_confirmation(window, cx, second_ok.clone(), second_cancel.clone());
                    window.draw(cx).clear(cx);
                })
                .expect("both dialogs open and draw");

            handle
                .update(cx, |_, window, cx| {
                    press(window, cx, "escape");
                    window.draw(cx).clear(cx);
                })
                .expect("escape reaches the top dialog");

            handle
                .update(cx, |_, window, cx| {
                    assert_eq!(second_cancel.get(), 1, "Escape cancels the top dialog");
                    assert_eq!(first_cancel.get(), 0, "the dialog below stays open");
                    assert_eq!(first_ok.get() + second_ok.get(), 0);
                    assert!(window.has_active_dialog(cx));
                })
                .expect("stacked assertions run");

            handle
                .update(cx, |_, window, cx| {
                    press(window, cx, "escape");
                    window.draw(cx).clear(cx);
                })
                .expect("escape reaches the remaining dialog");

            handle
                .update(cx, |_, window, cx| {
                    assert_eq!(first_cancel.get(), 1);
                    assert!(!window.has_active_dialog(cx));
                    assert!(
                        app.read(cx).query.search_focus.is_focused(window),
                        "closing the last dialog returns focus to the search box"
                    );
                })
                .expect("final assertions run");
        });
    }
}
