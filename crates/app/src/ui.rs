//! What views are made of besides the kit's components: how rows, panels and small buttons look everywhere.

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, WindowExt, button::*, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::window::theme::ActiveTones;

/// A small button that is only an icon, with what it does as its tooltip. Tab goes past it, to what is typed into or
/// says what it does.
pub fn icon_button(id: impl Into<ElementId>, icon: IconName, tip: impl Into<SharedString>) -> Button {
    Button::new(id).ghost().xsmall().icon(Icon::new(icon)).tooltip(tip).tab_stop(false)
}

pub trait Looks: InteractiveElement + Styled + FluentBuilder + Sized {
    /// A row to click: the chosen one in its color, and another one lit up under the mouse.
    fn choice(self, chosen: Option<Hsla>, cx: &App) -> Self {
        let lit = cx.tones().raised.opacity(0.6);
        let row = self.cursor_pointer();
        match chosen {
            Some(color) => row.bg(color),
            None => row.hover(|row| row.bg(lit)),
        }
    }

    /// A panel over what is behind it.
    fn floating(self, cx: &App) -> Self {
        let theme = cx.theme();
        self.rounded(theme.radius_lg).bg(theme.popover).border_1().border_color(theme.border).shadow_md()
    }
}

impl<E: InteractiveElement + Styled + FluentBuilder> Looks for E {}

/// Shades the window behind a card that wants the user first.
pub fn backdrop(id: &'static str, cx: &App) -> Stateful<Div> {
    div().id(id).absolute().inset_0().occlude().bg(cx.theme().overlay)
}

/// A card over the backdrop, which a click does not close.
pub fn card(cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(14.0))
        .bg(cx.theme().background)
        .border_1()
        .border_color(cx.theme().border)
        .shadow_xl()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// Asks the user what to do, over the window, and answers with the place of what they chose, or with `None` when they
/// leave everything as it is. The first is what Enter does.
pub fn ask_which(
    question: String,
    detail: &'static str,
    choices: &'static [&'static str],
    window: &mut Window,
    cx: &mut App,
) -> impl Future<Output = Option<usize>> + use<> {
    let (choose, chosen) = flume::bounded(1);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let buttons = choices.iter().enumerate().map(|(index, choice)| {
            let choose = choose.clone();
            let button = Button::new(*choice).label(*choice).when(index == 0, |button| button.primary());
            button.on_click(move |_, window, cx| {
                let _ = choose.try_send(index);
                window.close_dialog(cx);
            })
        });
        let cancel = Button::new("Cancel").ghost().label("Cancel");
        let cancel = cancel.on_click(|_, window, cx| window.close_dialog(cx));
        // The first has the focus, and is on the right, where the main one of several buttons is.
        let footer = h_flex().w_full().gap_2().flex_row_reverse().children(buttons).child(cancel);
        alert.title(question.clone()).description(detail).footer(footer)
    });
    // A dialog that is closed otherwise lets go of `choose`.
    async move { chosen.recv_async().await.ok() }
}

/// Words where there is nothing to show.
pub fn nothing(words: impl Into<SharedString>, cx: &App) -> Div {
    let place = div().size_full().p_4().flex().items_center().justify_center().text_center();
    place.text_color(cx.tones().ink.faint).child(words.into())
}

/// The title over a group of rows.
pub fn section(title: &'static str, cx: &App) -> Div {
    h_flex().flex_none().px_2().h(px(24.0)).text_xs().text_color(cx.tones().ink.faint).child(title)
}

/// A long list of rows of one height, of which only those in view are made.
pub fn rows<V: 'static, E: IntoElement>(
    id: &'static str,
    count: usize,
    cx: &Context<V>,
    row: impl Fn(&mut V, usize, &mut Context<V>) -> E + 'static,
) -> UniformList {
    let visible = cx.processor(move |view, range: std::ops::Range<usize>, _, cx| {
        range.map(|index| row(view, index, cx)).collect::<Vec<_>>()
    });
    uniform_list(id, count, visible)
}

/// Follows the mouse while something is dragged.
pub struct DragLabel(pub SharedString);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(cx.theme().radius)
            .bg(cx.tones().raised)
            .border_1()
            .border_color(cx.theme().primary)
            .text_color(cx.theme().foreground)
            .text_sm()
            .shadow_md()
            .child(self.0.clone())
    }
}

/// How long ago a time was, in its largest unit.
pub fn elapsed(since: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    match now.saturating_sub(since) {
        0..60 => "now".into(),
        seconds @ 60..3600 => format!("{}m", seconds / 60),
        seconds @ 3600..86400 => format!("{}h", seconds / 3600),
        seconds => format!("{}d", seconds / 86400),
    }
}
