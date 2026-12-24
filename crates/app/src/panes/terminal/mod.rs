//! A terminal pane: the window's copy of a program's screen, and the user's hands on it.

mod element;
mod find;
mod keys;
mod pointer;
mod shapes;
mod stream;
mod typing;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use casterm_proto::stream::Frame as Message;
use casterm_proto::terminal::Size as Grid;
use casterm_proto::{PaneId, Request};
use casterm_term::{Engine, Link};
use futures::FutureExt;
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex};
use gpui_kit::*;

use self::element::{Metrics, TerminalElement};
pub use self::element::{SmallTerminal, letters_at};
use self::find::Finding;
use self::pointer::Held;
use self::stream::Stream;
use crate::ui::Looks;
use crate::window::commands::*;
use crate::window::config::Config;
use crate::window::hub::{Hub, request, state};
use crate::window::text_scale::TextScale;
use crate::window::theme::{self, terminal_colors};

pub struct TerminalView {
    pane: PaneId,
    engine: Option<Engine>,
    stream: Stream,
    focus: FocusHandle,
    has_focus: bool,
    /// The exit code of a program that ended while its pane stays.
    exited: Option<i32>,
    /// The grid's size as last asked for, and where it is in the window.
    wanted: Option<Grid>,
    grid: Bounds<Pixels>,
    scale: f32,
    cursor_on: bool,
    textures: HashMap<(u32, u64), Arc<RenderImage>>,
    /// Text the input method still composes.
    composing: Option<String>,
    hovered_link: Option<Link>,
    /// The button held since it was pressed in the grid, and whether the program or a selection has it.
    held: Option<(MouseButton, Held)>,
    /// Parts of a row the wheel has turned so far.
    scrolled: f32,
    finding: Option<Finding>,
    _subscriptions: [Subscription; 7],
}

/// How long the window reads a program's output before it draws again.
const BUDGET: Duration = Duration::from_millis(4);
/// How long the window has for other things before it goes on with work that is not done.
const PAUSE: Duration = Duration::from_millis(1);
const RESTS_AFTER: Duration = Duration::from_secs(5);
const BLINK: Duration = Duration::from_millis(530);

impl TerminalView {
    pub fn new(pane: PaneId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stream = Stream::open(pane);
        let frames = stream.frames.clone();
        cx.spawn(async move |view, cx| {
            while let Some(first) = Self::next(&view, &frames, cx).await {
                let more = view.update(cx, |view, cx| {
                    let started = Instant::now();
                    view.receive(first, cx);
                    while started.elapsed() < BUDGET
                        && let Ok(frame) = view.stream.frames.try_recv()
                    {
                        view.receive(frame, cx);
                    }
                    cx.notify();
                    !view.stream.frames.is_empty()
                });
                match more {
                    Ok(true) => cx.background_executor().timer(PAUSE).await,
                    Ok(false) => {}
                    Err(_) => break,
                }
            }
        })
        .detach();

        let focus = cx.focus_handle();
        let subscriptions = [
            cx.on_focus(&focus, window, |view, window, cx| view.focus_changed(window, cx)),
            cx.on_blur(&focus, window, |view, window, cx| view.focus_changed(window, cx)),
            cx.observe_window_activation(window, |view, window, cx| view.focus_changed(window, cx)),
            cx.observe_global::<Config>(|_, cx| cx.notify()),
            cx.observe_global::<TextScale>(|_, cx| cx.notify()),
            cx.observe(&Hub::of(cx), |view, _, cx| view.look_whether_exited(cx)),
            theme::on_change(cx, |view, cx| {
                let colors = terminal_colors(cx).clone();
                view.with_engine(cx, |engine| {
                    let _ = engine.set_colors(&colors);
                });
            }),
        ];
        Self {
            pane,
            engine: None,
            stream,
            focus,
            has_focus: false,
            exited: state(cx).panes.get(&pane).and_then(|pane| pane.exited),
            wanted: None,
            grid: Bounds::default(),
            scale: 1.0,
            cursor_on: true,
            textures: HashMap::new(),
            composing: None,
            hovered_link: None,
            held: None,
            scrolled: 0.0,
            finding: None,
            _subscriptions: subscriptions,
        }
    }

    /// The next frame. While none comes for a while, the scrollback gives back most of its memory, a step at a time.
    async fn next(view: &WeakEntity<Self>, frames: &flume::Receiver<Message>, cx: &mut AsyncApp) -> Option<Message> {
        futures::select_biased! {
            frame = frames.recv_async().fuse() => return frame.ok(),
            () = cx.background_executor().timer(RESTS_AFTER).fuse() => {}
        }
        let compress = |view: &mut Self, _: &mut Context<Self>| view.engine.as_mut().is_some_and(Engine::compress);
        while frames.is_empty() && view.update(cx, compress).unwrap_or(false) {
            cx.background_executor().timer(PAUSE).await;
        }
        frames.recv_async().await.ok()
    }

    fn receive(&mut self, message: Message, cx: &mut Context<Self>) {
        match message {
            Message::Snapshot(snapshot) => {
                let cell = self.wanted.map_or((16, 34), |wanted| wanted.cell);
                // The snapshot does not carry the theme.
                match Engine::restore(&snapshot, cell, terminal_colors(cx)) {
                    Ok(engine) => self.engine = Some(engine),
                    Err(error) => eprintln!("pane {}'s screen cannot be read: {error}", self.pane),
                }
            }
            Message::Output(output) => {
                if let Some(engine) = &mut self.engine {
                    // The daemon answers programs' questions; what else they ask for reaches the window as events.
                    engine.write(&output);
                }
            }
            Message::Size(size) => {
                if let Some(engine) = &mut self.engine {
                    let _ = engine.resize(size);
                }
            }
            Message::Input(_) | Message::Focus(_) => {}
        }
    }

    fn look_whether_exited(&mut self, cx: &mut Context<Self>) {
        let exited = state(cx).panes.get(&self.pane).and_then(|pane| pane.exited);
        if self.exited != exited {
            self.exited = exited;
            cx.notify();
        }
    }

    fn send(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            let _ = self.stream.to_program.send(Message::Input(bytes));
        }
    }

    fn with_engine(&mut self, cx: &mut Context<Self>, act: impl FnOnce(&mut Engine)) {
        if let Some(engine) = &mut self.engine {
            act(engine);
            cx.notify();
        }
    }

    fn focus_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        let focused = self.focus.is_focused(window) && window.is_window_active();
        if focused == self.has_focus {
            return;
        }
        self.has_focus = focused;
        let _ = self.stream.to_program.send(Message::Focus(focused));
        if let Some(report) = self.engine.as_ref().and_then(|engine| engine.encode_focus(focused)) {
            self.send(report);
        }
        self.cursor_on = true;
        if focused {
            self.take_size_back();
            self.blink(cx);
        }
        cx.notify();
    }

    /// Turns a blinking cursor on and off while the pane has the user, and sleeps otherwise.
    fn blink(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor().timer(BLINK).await;
                let goes_on = view.update(cx, |view, cx| {
                    let cursor = view.engine.as_mut().and_then(|engine| engine.frame().ok()?.cursor);
                    let on = !cursor.is_some_and(|cursor| cursor.blinks) || !view.cursor_on;
                    if view.cursor_on != on {
                        view.cursor_on = on;
                        cx.notify();
                    }
                    view.has_focus
                });
                if !goes_on.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Asks the program for as many columns and rows as there is room for.
    fn fit(&mut self, grid: Bounds<Pixels>, metrics: &Metrics, scale: f32) {
        (self.grid, self.scale) = (grid, scale);
        let cells = |space: Pixels, cell: Pixels| (space / cell).floor().clamp(2.0, 1000.0) as u16;
        let device = |length: Pixels| (f32::from(length) * scale).round() as u16;
        let wanted = Grid {
            cols: cells(grid.size.width, metrics.cell.width),
            rows: cells(grid.size.height, metrics.cell.height),
            cell: (device(metrics.cell.width), device(metrics.cell.height)),
        };
        if self.wanted.replace(wanted) != Some(wanted) {
            let _ = self.stream.to_program.send(Message::Size(wanted));
        }
    }

    /// Gives the program the size it has here again, after a phone gave it its own.
    fn take_size_back(&self) {
        let has = self.engine.as_ref().map(Engine::size);
        let taken = |wanted: &Grid| has.is_some_and(|has| (has.cols, has.rows) != (wanted.cols, wanted.rows));
        if let Some(wanted) = self.wanted.filter(taken) {
            let _ = self.stream.to_program.send(Message::Size(wanted));
        }
    }

    /// What stands under a program that ended while its pane stays.
    fn render_exited(&self, code: i32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pane = self.pane;
        h_flex()
            .absolute()
            .bottom_2()
            .right_3()
            .gap_2()
            .px_2()
            .py_1()
            .floating(cx)
            .text_sm()
            .text_color(if code == 0 { cx.theme().muted_foreground } else { cx.theme().danger })
            .child(if code == 0 { "Finished".to_owned() } else { format!("Ended with exit code {code}") })
            .child(
                Button::new("restart")
                    .xsmall()
                    .icon(Icon::new(IconName::RotateCcw))
                    .label("Start again")
                    .on_click(move |_, _, cx| request(Request::Restart { pane }, cx)),
            )
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let finding = self.finding.as_ref().map(|finding| self.render_finding(finding, cx).into_any_element());
        let exited = self.exited.map(|code| self.render_exited(code, cx).into_any_element());
        let pane = self.pane;
        div()
            .id("terminal")
            .key_context(TERMINAL)
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(|view, _: &Paste, _, cx| view.paste(cx)))
            .on_action(cx.listener(|view, _: &SelectAll, _, cx| view.with_engine(cx, Engine::select_all)))
            .on_action(
                cx.listener(|view, _: &PreviousPrompt, _, cx| view.with_engine(cx, |it| it.scroll_to_prompt(-1))),
            )
            .on_action(cx.listener(|view, _: &NextPrompt, _, cx| view.with_engine(cx, |it| it.scroll_to_prompt(1))))
            .on_action(move |_: &Clear, _, cx| request(Request::Clear { pane }, cx))
            .on_action(cx.listener(Self::toggle_find))
            .on_drop(cx.listener(Self::drop_files))
            .child(TerminalElement { view: cx.entity() })
            .children(finding)
            .children(exited)
            .context_menu(|menu, _, _| {
                menu.menu("Copy", Box::new(Copy))
                    .menu("Paste", Box::new(Paste))
                    .menu("Select all", Box::new(SelectAll))
                    .menu("Find", Box::new(Find))
                    .menu("Clear", Box::new(Clear))
                    .separator()
                    .menu("Split right", Box::new(SplitRight))
                    .menu("Split down", Box::new(SplitDown))
                    .menu("Move to a tab of its own", Box::new(PaneToTab))
                    .separator()
                    .menu("Close", Box::new(ClosePane))
            })
    }
}
