//! What views are made of besides the kit's components: how rows, panels and small buttons look everywhere.

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::window::commands::chord_of;
use crate::window::light::glow;
use crate::window::theme::ActiveTones;

/// A small button that is only an icon, in the color of what it lies on, with what it does as its tooltip.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: IconName,
    tip: SharedString,
    /// The command it runs, if it runs one.
    command: Option<Box<dyn Action>>,
    size: Pixels,
    color: Option<Hsla>,
    is_disabled: bool,
    is_selected: bool,
    act: Option<ClickHandler>,
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

pub fn icon_button(id: impl Into<ElementId>, icon: IconName, tip: impl Into<SharedString>) -> IconButton {
    IconButton {
        id: id.into(),
        icon,
        tip: tip.into(),
        command: None,
        size: px(26.0),
        color: None,
        is_disabled: false,
        is_selected: false,
        act: None,
    }
}

/// A button that runs a command, whose keys its tooltip tells.
pub fn command_button(id: &'static str, icon: IconName, tip: &'static str, command: impl Action) -> IconButton {
    let button = IconButton { command: Some(command.boxed_clone()), ..icon_button(id, icon, tip) };
    button.on_click(move |_, window, cx| window.dispatch_action(command.boxed_clone(), cx))
}

impl IconButton {
    pub fn on_click(self, act: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self { act: Some(Box::new(act)), ..self }
    }

    pub fn size(self, size: Pixels) -> Self {
        Self { size, ..self }
    }

    pub fn color(self, color: Hsla) -> Self {
        Self { color: Some(color), ..self }
    }

    pub fn disabled(self, is_disabled: bool) -> Self {
        Self { is_disabled, ..self }
    }

    pub fn selected(self, is_selected: bool) -> Self {
        Self { is_selected, ..self }
    }
}

impl RenderOnce for IconButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (hover, select, radius) = (cx.tones().hover, cx.tones().select, cx.theme().radius);
        let Self { tip, command, act, .. } = self;
        let button = h_flex()
            .id(self.id)
            .role(Role::Button)
            .aria_label(tip.clone())
            .flex_none()
            .size(self.size)
            .justify_center()
            .rounded(radius)
            .when_some(self.color, |button, color| button.text_color(color))
            .when(self.is_selected, |button| button.bg(select))
            .child(Icon::new(self.icon).size(self.size * 0.54))
            .tooltip(move |window, cx| {
                let tip = Tooltip::new(tip.clone());
                let tip = command.iter().fold(tip, |tip, command| tip.action(&**command, None));
                tip.build(window, cx)
            });
        if self.is_disabled {
            return button.opacity(0.4);
        }
        button
            .hover(|button| button.bg(hover))
            // Neither what is behind it nor the keyboard notices.
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .when_some(act, |button, act| button.on_click(act))
    }
}

/// What a button with words is for: to let an agent go on, to do the main thing, or for anything else.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pill {
    Lit,
    Main,
    Soft,
}

/// A button with words, on the island and wherever agents are answered.
#[derive(IntoElement)]
pub struct PillButton {
    id: ElementId,
    words: SharedString,
    kind: Pill,
    chord: Option<Keystroke>,
    is_large: bool,
    act: Option<ClickHandler>,
}

pub fn pill(id: impl Into<ElementId>, words: impl Into<SharedString>, kind: Pill) -> PillButton {
    PillButton { id: id.into(), words: words.into(), kind, chord: None, is_large: false, act: None }
}

impl PillButton {
    pub fn large(self) -> Self {
        Self { is_large: true, ..self }
    }

    /// Tells the keys that do the same.
    pub fn keys(self, chord: Option<Keystroke>) -> Self {
        Self { chord, ..self }
    }

    pub fn on_click(self, act: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self { act: Some(Box::new(act)), ..self }
    }
}

impl RenderOnce for PillButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (tones, theme) = (*cx.tones(), cx.theme());
        let (height, aside, small) = if self.is_large { (29.0, 13.0, 13.0) } else { (24.0, 10.0, 12.5) };
        let (ground, over, ink) = match self.kind {
            Pill::Lit => (
                tones.answer.paint(),
                tones.answer.map(|color| color.blend(white().opacity(0.2))).paint(),
                tones.answer_ink,
            ),
            Pill::Main => (theme.primary.into(), theme.primary.opacity(0.88).into(), theme.primary_foreground),
            Pill::Soft => (tones.hover.into(), tones.select.into(), tones.ink.text),
        };
        h_flex()
            .id(self.id)
            .role(Role::Button)
            .aria_label(self.words.clone())
            .flex_none()
            .h(px(height))
            .px(px(aside))
            .gap(px(6.0))
            .rounded_full()
            .bg(ground)
            .text_color(ink)
            .text_size(px(small))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .hover(|button| button.bg(over))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .child(div().min_w_0().max_w(px(430.0)).truncate().child(self.words))
            .children(self.chord.map(|chord| div().opacity(0.7).child(caps(&chord).concat())))
            .when_some(self.act, |button, act| {
                button.on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    act(event, window, cx);
                })
            })
    }
}

/// A chord as what is on its keys, each on its own.
fn caps(chord: &Keystroke) -> Vec<String> {
    let Keystroke { modifiers, key, .. } = chord;
    let names =
        if cfg!(target_os = "macos") { ["⌃", "⌥", "⇧", "⌘"] } else { ["Ctrl+", "Alt+", "Shift+", "Super+"] };
    let held = [modifiers.control, modifiers.alt, modifiers.shift, modifiers.platform];
    let held = held.into_iter().zip(names).filter(|(is_held, _)| *is_held).map(|(_, name)| name.to_owned());
    let key = match key.as_str() {
        "enter" => "↩".into(),
        "escape" => "esc".into(),
        "backspace" => "⌫".into(),
        "tab" => "⇥".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "left" => "←".into(),
        "right" => "→".into(),
        key => key.to_uppercase(),
    };
    held.chain([key]).collect()
}

/// A chord as small keys.
pub fn keys(chord: &Keystroke, cx: &App) -> Div {
    let tones = cx.tones();
    let cap = |cap: String| {
        let key = h_flex().h(px(17.0)).min_w(px(17.0)).px(px(4.0)).justify_center().rounded(px(4.0));
        key.bg(tones.hover).text_color(tones.ink.faint).text_size(px(11.0)).child(cap)
    };
    h_flex().flex_none().gap(px(2.0)).children(caps(chord).into_iter().map(cap))
}

/// The chord of the command an action is, as it is written in a line.
pub fn written(action: &dyn Action, cx: &App) -> Option<String> {
    chord_of(action, cx).map(|chord| caps(&chord).concat())
}

/// The keys of the command an action is, if it has any.
pub fn keys_of(action: &dyn Action, cx: &App) -> Option<Div> {
    chord_of(action, cx).map(|chord| keys(&chord, cx))
}

/// How wide some words are in the interface's font.
pub fn width_of(words: SharedString, weight: FontWeight, window: &Window, cx: &App) -> Pixels {
    let theme = cx.theme();
    let run = TextRun {
        len: words.len(),
        font: Font { weight, ..font(theme.font_family.clone()) },
        color: theme.foreground,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window.text_system().shape_line(words, theme.font_size, &[run], None).width()
}

pub trait Looks: InteractiveElement + Styled + FluentBuilder + Sized {
    /// A row to click: the chosen one stands out, and another one under the pointer does a little.
    fn choice(self, is_chosen: bool, cx: &App) -> Self {
        let (select, hover) = (cx.tones().select, cx.tones().hover);
        if is_chosen { self.bg(select) } else { self.hover(|row| row.bg(hover)) }
    }

    /// A panel over what is behind it.
    fn floating(self, cx: &App) -> Self {
        let tones = cx.tones();
        let below = BoxShadow::new(px(0.0), px(10.0), tones.shadow).blur_radius(px(15.0));
        self.rounded(cx.theme().radius_lg).bg(tones.raised).shadow(vec![below, glow(tones.line, 0.0, 1.0)])
    }
}

impl<E: InteractiveElement + Styled + FluentBuilder> Looks for E {}

/// Whether something is taken: not at all, in part, or all of it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    None,
    Some,
    All,
}

/// A box to tick.
pub fn tick(id: impl Into<ElementId>, ticked: Tick, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let mark = match ticked {
        Tick::None => None,
        Tick::Some => Some(IconName::Minus),
        Tick::All => Some(IconName::Check),
    };
    h_flex()
        .id(id)
        .role(Role::CheckBox)
        .aria_label(label)
        .aria_toggled(match ticked {
            Tick::None => Toggled::False,
            Tick::Some => Toggled::Mixed,
            Tick::All => Toggled::True,
        })
        .flex_none()
        .size(px(15.0))
        .justify_center()
        .rounded(px(5.0))
        .map(|tick| match mark {
            Some(mark) => {
                let mark = Icon::new(mark).size(px(11.0)).text_color(theme.primary_foreground);
                tick.bg(theme.primary).child(mark)
            }
            None => tick.border_1().border_color(cx.tones().ink.faint.opacity(0.8)),
        })
}

/// How many lines were added and removed.
pub fn line_counts(added: usize, removed: usize, cx: &App) -> Div {
    let count = |sign: &str, count: usize, color: Hsla| {
        (count > 0).then(|| div().text_color(color).child(format!("{sign}{count}")))
    };
    let theme = cx.theme();
    let counts = h_flex().flex_none().gap(px(6.0)).text_size(px(11.5));
    counts.children(count("+", added, theme.green)).children(count("−", removed, theme.red))
}

/// Words where there is nothing to show.
pub fn nothing(words: impl Into<SharedString>, cx: &App) -> Div {
    let place = div().size_full().p_4().flex().items_center().justify_center().text_center();
    place.text_color(cx.tones().ink.faint).child(words.into())
}

/// The title over a group of rows.
pub fn section(title: &'static str, cx: &App) -> Div {
    let title =
        h_flex().flex_none().px_2().h(px(24.0)).text_size(px(12.0)).font_weight(FontWeight::MEDIUM).child(title);
    title.text_color(cx.tones().ink.faint)
}

/// The bar at the top of a pane, with what can be done in it.
pub fn bar() -> Div {
    h_flex().flex_none().h(px(40.0)).px(px(10.0)).gap(px(6.0))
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
pub struct DragLabel {
    words: SharedString,
    is_shown: Box<dyn Fn(&App) -> bool>,
}

impl DragLabel {
    pub fn new(words: SharedString) -> Self {
        Self { words, is_shown: Box::new(|_| true) }
    }

    /// Shows it only while something holds.
    pub fn shown_if(self, is_shown: impl Fn(&App) -> bool + 'static) -> Self {
        Self { is_shown: Box::new(is_shown), ..self }
    }
}

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tones = cx.tones();
        div().when((self.is_shown)(cx), |label| {
            label
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(9.0))
                .bg(tones.raised)
                .text_color(tones.ink.text)
                .shadow(vec![BoxShadow::new(px(0.0), px(14.0), tones.shadow).blur_radius(px(17.0))])
                .child(self.words.clone())
        })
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
