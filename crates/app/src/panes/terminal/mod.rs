//! A terminal pane: the window's copy of a program's screen, and the user's hands on it.

mod element;
mod keys;
mod shapes;
mod stream;

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use casterm_proto::stream::Frame as Message;
use casterm_proto::{PaneId, Request, paths};
use casterm_term::{Button as MouseKey, Colors, Engine, Frame, KeyAction, Link, MouseAction, MouseInput, Rgb, Size as Grid};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex};
use gpui_kit::*;

use self::element::{Metrics, TerminalElement};
use self::stream::Stream;
use crate::window::commands::*;
use crate::window::config::Config;
use crate::window::hub::Hub;
use crate::window::text_scale::TextScale;

pub struct TerminalView {
    pane: PaneId,
    hub: Entity<Hub>,
    engine: Option<Engine>,
    stream: Stream,
    focus: FocusHandle,
    font: Font,
    /// The grid's size as last asked for, and where it is in the window.
    wanted: Option<Grid>,
    grid: Bounds<Pixels>,
    scale: f32,
    composing: Option<String>,
    hovered_link: Option<Link>,
    /// The button held since it was pressed in the grid, and whether the program or a selection has it.
    held: Option<(MouseButton, Held)>,
    scrolled: f32,
    cursor_on: bool,
    textures: HashMap<(u32, u64), Arc<RenderImage>>,
    find: Option<Find>,
    has_focus: bool,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    Program,
    Selection,
}

struct Find {
    input: Entity<InputState>,
    /// The selected match's place among all of them.
    found: Option<(usize, usize)>,
    _events: Subscription,
}

/// How long the window reads a program's output before it draws again.
const BUDGET: Duration = Duration::from_millis(4);
const BLINK: Duration = Duration::from_millis(530);
const SCROLL_LINES: f32 = 3.0;

impl TerminalView {
    pub fn new(pane: PaneId, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stream = Stream::open(pane);
        let frames = stream.frames.clone();
        cx.spawn(async move |view, cx| {
            while let Ok(first) = frames.recv_async().await {
                let more = view.update(cx, |view, cx| {
                    let started = Instant::now();
                    view.receive(first, cx);
                    let mut more = false;
                    while let Ok(frame) = view.stream.frames.try_recv() {
                        view.receive(frame, cx);
                        if started.elapsed() > BUDGET {
                            more = true;
                            break;
                        }
                    }
                    cx.notify();
                    more
                });
                match more {
                    // Let the window draw and take input before the rest.
                    Ok(true) => cx.background_executor().timer(Duration::from_millis(1)).await,
                    Ok(false) => {}
                    Err(_) => break,
                }
            }
        })
        .detach();

        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus(&focus, window, |view, window, cx| view.focus_changed(window, cx)),
            cx.on_blur(&focus, window, |view, window, cx| view.focus_changed(window, cx)),
            cx.observe_window_activation(window, |view, window, cx| view.focus_changed(window, cx)),
            cx.observe_global::<Config>(|_, cx| cx.notify()),
            cx.observe_global::<TextScale>(|_, cx| cx.notify()),
        ];
        Self {
            pane,
            hub,
            engine: None,
            stream,
            focus,
            font: font(cx.global::<Config>().window.font.clone()),
            wanted: None,
            grid: Bounds::default(),
            scale: 1.0,
            composing: None,
            hovered_link: None,
            held: None,
            scrolled: 0.0,
            cursor_on: true,
            textures: HashMap::new(),
            find: None,
            has_focus: false,
            _subscriptions: subscriptions,
        }
    }

    fn receive(&mut self, message: Message, cx: &mut Context<Self>) {
        match message {
            Message::Snapshot(snapshot) => {
                let cell = self.wanted.map_or((16, 34), |wanted| wanted.cell);
                match Engine::restore(&snapshot, cell, &colors(cx)) {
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
            Message::Size { cols, rows, cell } => {
                if let Some(engine) = &mut self.engine {
                    let _ = engine.resize(Grid { cols, rows, cell: (cell.0.into(), cell.1.into()) });
                }
            }
            Message::Exited(_) | Message::Input(_) | Message::Focus(_) => {}
        }
    }

    fn send(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            let _ = self.stream.to_program.send(Message::Input(bytes));
        }
    }

    /// Sends what the user typed, and shows the present again if they had scrolled away.
    fn typed(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if bytes.is_empty() {
            return;
        }
        if let Some(engine) = &mut self.engine {
            engine.scroll_to_bottom();
            engine.clear_selection();
        }
        self.cursor_on = true;
        self.send(bytes);
        cx.notify();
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
                    let blinks = view.frame().and_then(|frame| frame.cursor).is_some_and(|cursor| cursor.blinks);
                    if blinks || !view.cursor_on {
                        view.cursor_on = !blinks || !view.cursor_on;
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

    fn metrics(&self, window: &Window, cx: &App) -> Metrics {
        let config = &cx.global::<Config>().window;
        element::measure(&self.font, cx.global::<TextScale>().code(config), config.line_height, window)
    }

    fn fit(&mut self, grid: Bounds<Pixels>, metrics: Metrics, scale: f32) {
        self.grid = grid;
        self.scale = scale;
        let cells = |space: Pixels, cell: Pixels| (space / cell).floor().clamp(2.0, 1000.0) as u16;
        let device = |length: Pixels| (f32::from(length) * scale).round() as u32;
        let wanted = Grid {
            cols: cells(grid.size.width, metrics.cell.width),
            rows: cells(grid.size.height, metrics.cell.height),
            cell: (device(metrics.cell.width), device(metrics.cell.height)),
        };
        if self.wanted != Some(wanted) {
            self.wanted = Some(wanted);
            let cell = (wanted.cell.0 as u16, wanted.cell.1 as u16);
            let _ = self.stream.to_program.send(Message::Size { cols: wanted.cols, rows: wanted.rows, cell });
        }
    }

    fn frame(&mut self) -> Option<Frame> {
        self.engine.as_mut()?.frame().ok().cloned()
    }

    fn texture(&mut self, image: &casterm_term::Image) -> Option<Arc<RenderImage>> {
        if let Some(texture) = self.textures.get(&image.key) {
            return Some(texture.clone());
        }
        let texture = element::texture(image)?;
        // Another generation of the same image will not be drawn again.
        self.textures.retain(|(id, _), _| *id != image.key.0);
        self.textures.insert(image.key, texture.clone());
        Some(texture)
    }

    /// A place in the window as device pixels in the grid.
    fn in_grid(&self, position: Point<Pixels>) -> (f32, f32) {
        let place = position - self.grid.origin;
        (f32::from(place.x) * self.scale, f32::from(place.y) * self.scale)
    }

    fn cell(&self, position: Point<Pixels>) -> Option<(u16, u16)> {
        let ((x, y), size) = (self.in_grid(position), self.engine.as_ref()?.size());
        let (col, row) = (x / size.cell.0 as f32, y / size.cell.1 as f32);
        let inside = col >= 0.0 && row >= 0.0 && col < f32::from(size.cols) && row < f32::from(size.rows);
        inside.then_some((col as u16, row as u16))
    }

    fn listen(view: &Entity<Self>, hitbox: &Hitbox, window: &mut Window) {
        let (this, over) = (view.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && over.is_hovered(window) {
                this.update(cx, |view, cx| view.mouse_down(event, window, cx));
            }
        });
        let this = view.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                this.update(cx, |view, cx| view.mouse_up(event, cx));
            }
        });
        let (this, over) = (view.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                let hovered = over.is_hovered(window);
                this.update(cx, |view, cx| view.mouse_move(event, hovered, cx));
            }
        });
        let (this, over) = (view.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && over.should_handle_scroll(window) {
                this.update(cx, |view, cx| view.scroll(event, cx));
            }
        });
        window.set_cursor_style(CursorStyle::IBeam, hitbox);
    }

    fn mouse_input(&self, action: MouseAction, button: Option<MouseKey>, modifiers: Modifiers, at: Point<Pixels>) -> MouseInput {
        let (x, y) = self.in_grid(at);
        MouseInput { action, button, mods: keys::mods(modifiers), x, y }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        if event.modifiers.platform && event.button == MouseButton::Left {
            if let Some(link) = self.link_at(event.position) {
                self.open(&link, event.modifiers.shift, cx);
            }
            return;
        }
        let input = self.mouse_input(MouseAction::Press, keys::button(event.button), event.modifiers, event.position);
        let Some(engine) = &mut self.engine else { return };
        // Shift selects where a program would take the mouse.
        if engine.wants_mouse() && !event.modifiers.shift {
            let bytes = engine.encode_mouse(input).unwrap_or_default();
            self.held = Some((event.button, Held::Program));
            return self.send(bytes);
        }
        match event.button {
            MouseButton::Left => {
                let _ = engine.select_start(input.x.into(), input.y.into());
                self.held = Some((event.button, Held::Selection));
            }
            MouseButton::Middle => self.paste_text(cx),
            _ => {}
        }
        cx.notify();
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some((button, held)) = self.held.filter(|(button, _)| *button == event.button) else { return };
        self.held = None;
        let input = self.mouse_input(MouseAction::Release, keys::button(button), event.modifiers, event.position);
        let Some(engine) = &mut self.engine else { return };
        match held {
            Held::Program => {
                let bytes = engine.encode_mouse(input).unwrap_or_default();
                self.send(bytes);
            }
            Held::Selection => {
                let _ = engine.select_end(input.x.into(), input.y.into());
            }
        }
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, hovered: bool, cx: &mut Context<Self>) {
        let button = event.pressed_button.and_then(keys::button);
        let input = self.mouse_input(MouseAction::Move, button, event.modifiers, event.position);
        let link = (hovered && event.modifiers.platform).then(|| self.link_at(event.position)).flatten();
        if link != self.hovered_link {
            self.hovered_link = link;
            cx.notify();
        }
        let Some(engine) = &mut self.engine else { return };
        match self.held {
            Some((_, Held::Selection)) => {
                // Past an edge the view follows the mouse.
                let height = f32::from(engine.size().rows) * engine.size().cell.1 as f32;
                if input.y < 0.0 {
                    engine.scroll(-1);
                } else if input.y > height {
                    engine.scroll(1);
                }
                let _ = engine.select_drag(input.x.into(), input.y.into(), event.modifiers.alt);
                cx.notify();
            }
            held if held.is_some() || hovered => {
                if engine.wants_mouse() && !event.modifiers.shift {
                    let bytes = engine.encode_mouse(input).unwrap_or_default();
                    self.send(bytes);
                }
            }
            _ => {}
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(engine) = &mut self.engine else { return };
        let row = engine.size().cell.1 as f32 / self.scale;
        self.scrolled += match event.delta {
            ScrollDelta::Pixels(delta) => f32::from(delta.y) / row,
            ScrollDelta::Lines(delta) => delta.y * SCROLL_LINES,
            ScrollDelta::Pages(delta) => delta.y * f32::from(engine.size().rows),
        };
        let rows = self.scrolled.trunc();
        self.scrolled -= rows;
        if rows == 0.0 {
            return;
        }
        let up = rows > 0.0;
        if engine.wants_mouse() && !event.modifiers.shift {
            let button = if up { MouseKey::WheelUp } else { MouseKey::WheelDown };
            let input = self.mouse_input(MouseAction::Press, Some(button), event.modifiers, event.position);
            let once = self.engine.as_mut().and_then(|engine| engine.encode_mouse(input).ok()).unwrap_or_default();
            self.send(once.repeat(rows.abs() as usize));
        } else if engine.full_screen() {
            // A pager that does not listen to the mouse scrolls with the arrows.
            let key = if up { "up" } else { "down" };
            let press = keys::press(&Keystroke::parse(key).unwrap_or_default(), KeyAction::Press, true);
            let once = engine.encode_key(&press).unwrap_or_default();
            self.send(once.repeat(rows.abs() as usize));
        } else {
            engine.scroll(-rows as isize);
            cx.notify();
        }
    }

    fn link_at(&self, position: Point<Pixels>) -> Option<Link> {
        let (col, row) = self.cell(position)?;
        self.engine.as_ref()?.link_at(col, row)
    }

    fn open(&self, link: &Link, elsewhere: bool, cx: &mut Context<Self>) {
        let website = link.target.starts_with("http");
        let local = link.target.contains("://localhost") || link.target.contains("://127.0.0.1");
        if website && (elsewhere || !local && !cx.global::<Config>().window.open_links) {
            return cx.open_url(&link.target);
        }
        let request =
            Request::Open { target: link.target.clone(), line: None, pane: Some(self.pane), cwd: None };
        self.hub.update(cx, |hub, cx| hub.request(request, cx));
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let option_as_alt = cx.global::<Config>().window.option_as_alt;
        let stroke = &event.keystroke;
        if stroke.modifiers.platform || self.composing.is_some() {
            return;
        }
        let Some(engine) = &mut self.engine else { return };
        if keys::types_text(stroke, option_as_alt) && !engine.reports_all_keys() {
            // The system's text input delivers it, composed where the language needs it.
            return;
        }
        let action = if event.is_held { KeyAction::Repeat } else { KeyAction::Press };
        let bytes = engine.encode_key(&keys::press(stroke, action, option_as_alt)).unwrap_or_default();
        if !bytes.is_empty() {
            cx.stop_propagation();
            self.typed(bytes, cx);
        }
    }

    fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let option_as_alt = cx.global::<Config>().window.option_as_alt;
        if event.keystroke.modifiers.platform || self.composing.is_some() {
            return;
        }
        let Some(engine) = self.engine.as_mut().filter(|engine| engine.reports_releases()) else { return };
        let press = keys::press(&event.keystroke, KeyAction::Release, option_as_alt);
        let bytes = engine.encode_key(&press).unwrap_or_default();
        self.send(bytes);
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.engine.as_ref().and_then(Engine::selected_text) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste_text(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        let mut text = item.text().unwrap_or_default();
        if text.is_empty() {
            // Agents take a picture as the path of its file.
            let pictures: Vec<String> = item.entries().iter().filter_map(save_picture).collect();
            text = pictures.join(" ");
        }
        self.paste_into(&text, cx);
    }

    fn paste_into(&mut self, text: &str, cx: &mut Context<Self>) {
        let bytes = self.engine.as_ref().and_then(|engine| engine.encode_paste(text).ok()).unwrap_or_default();
        self.typed(bytes, cx);
    }

    fn drop_files(&mut self, files: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let quoted: Vec<String> = files.paths().iter().map(|path| quote(&path.to_string_lossy())).collect();
        self.focus.focus(window, cx);
        self.paste_into(&format!("{} ", quoted.join(" ")), cx);
    }

    fn with_engine(&mut self, cx: &mut Context<Self>, act: impl FnOnce(&mut Engine)) {
        if let Some(engine) = &mut self.engine {
            act(engine);
            cx.notify();
        }
    }

    fn toggle_find(&mut self, _: &super::super::window::commands::Find, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_some() {
            return self.end_find(window, cx);
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |view, _, event, window, cx| match event {
            InputEvent::Change => view.find_next(true, cx),
            InputEvent::PressEnter { shift, .. } => view.find_next(!shift, cx),
            InputEvent::Blur if view.find_text(cx).is_empty() => view.end_find(window, cx),
            _ => {}
        });
        self.find = Some(Find { input, found: None, _events: events });
        cx.notify();
    }

    fn find_text(&self, cx: &App) -> String {
        self.find.as_ref().map(|find| find.input.read(cx).value().to_string()).unwrap_or_default()
    }

    fn find_next(&mut self, older: bool, cx: &mut Context<Self>) {
        let text = self.find_text(cx);
        let Some(engine) = &mut self.engine else { return };
        let found = if text.is_empty() {
            engine.end_find();
            None
        } else {
            engine.find(&text, older).ok().flatten()
        };
        if let Some(find) = &mut self.find {
            find.found = found;
        }
        cx.notify();
    }

    fn end_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.with_engine(cx, Engine::end_find);
        self.focus.focus(window, cx);
    }

    fn render_find(&self, find: &Find, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = match find.found {
            Some((at, total)) => format!("{at} of {total}"),
            None => "none".into(),
        };
        h_flex()
            .absolute()
            .top_2()
            .right_3()
            .gap_1()
            .p_1()
            .rounded(cx.theme().radius_lg)
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .shadow_md()
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    view.end_find(window, cx);
                }
            }))
            .child(Input::new(&find.input).small().w(px(200.0)).appearance(false))
            .child(div().px_1().text_xs().text_color(cx.theme().muted_foreground).child(count))
            .child(
                Button::new("older")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::ChevronUp))
                    .on_click(cx.listener(|view, _, _, cx| view.find_next(true, cx))),
            )
            .child(
                Button::new("newer")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::ChevronDown))
                    .on_click(cx.listener(|view, _, _, cx| view.find_next(false, cx))),
            )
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
            .rounded(cx.theme().radius_lg)
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .text_sm()
            .text_color(if code == 0 { cx.theme().muted_foreground } else { cx.theme().danger })
            .child(if code == 0 { "Finished".to_owned() } else { format!("Ended with exit code {code}") })
            .child(Button::new("restart").xsmall().icon(Icon::new(IconName::RotateCcw)).label("Start again").on_click(cx.listener(
                move |view, _, _, cx| view.hub.update(cx, |hub, cx| hub.request(Request::Restart { pane }, cx)),
            )))
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.font = font(cx.global::<Config>().window.font.clone());
        let exited = self.hub.read(cx).state.panes.get(&self.pane).and_then(|pane| pane.exited);
        let find = self.find.as_ref().map(|find| self.render_find(find, cx).into_any_element());
        let exited = exited.map(|code| self.render_exited(code, cx).into_any_element());
        div()
            .id("terminal")
            .key_context(TERMINAL)
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(cx.theme().background)
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(|view, _: &Paste, _, cx| view.paste_text(cx)))
            .on_action(cx.listener(|view, _: &SelectAll, _, cx| view.with_engine(cx, Engine::select_all)))
            .on_action(cx.listener(|view, _: &PreviousPrompt, _, cx| view.with_engine(cx, |it| it.scroll_to_prompt(-1))))
            .on_action(cx.listener(|view, _: &NextPrompt, _, cx| view.with_engine(cx, |it| it.scroll_to_prompt(1))))
            // The shell draws its prompt again after a form feed; the scrollback goes on this side and the daemon's.
            .on_action(cx.listener(|view, _: &Clear, _, cx| {
                let pane = view.pane;
                view.hub.update(cx, |hub, cx| hub.request(Request::Clear { pane }, cx));
            }))
            .on_action(cx.listener(Self::toggle_find))
            .on_drop(cx.listener(Self::drop_files))
            .child(TerminalElement { view: cx.entity() })
            .children(find)
            .children(exited)
            .context_menu(|menu, _, _| {
                menu.menu("Copy", Box::new(Copy))
                    .menu("Paste", Box::new(Paste))
                    .menu("Select all", Box::new(SelectAll))
                    .menu("Find", Box::new(crate::window::commands::Find))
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

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.composing.as_ref().map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composing = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing = None;
        self.typed(text.as_bytes().to_vec(), cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing = Some(text.to_owned()).filter(|text| !text.is_empty());
        cx.notify();
    }

    /// Where the input method puts its candidates: at the cursor.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let scale = self.scale;
        let cell = self.engine.as_ref()?.size().cell;
        let cell = size(px(cell.0 as f32 / scale), px(cell.1 as f32 / scale));
        let cursor = self.frame()?.cursor?;
        let origin = element.origin + point(cell.width * f32::from(cursor.col), cell.height * f32::from(cursor.row));
        Some(Bounds { origin, size: cell })
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// The colors the engine starts with. The daemon's snapshot does not carry the theme.
fn colors(cx: &App) -> Colors {
    let colors = crate::window::theme::terminal_colors(cx);
    let rgb = |index: usize| {
        let [r, g, b] = colors[index];
        Rgb { r, g, b }
    };
    Colors {
        foreground: rgb(0),
        background: rgb(1),
        cursor: rgb(2),
        ansi: std::array::from_fn(|index| rgb(index + 3)),
        dark: cx.theme().is_dark(),
    }
}

fn quote(path: &str) -> String {
    let plain = path.chars().all(|c| c.is_alphanumeric() || "/._-+@%".contains(c));
    if plain { path.to_owned() } else { format!("'{}'", path.replace('\'', r"'\''")) }
}

/// Keeps a picture from the clipboard as a file, and answers with its path.
fn save_picture(entry: &ClipboardEntry) -> Option<String> {
    let ClipboardEntry::Image(image) = entry else { return None };
    let folder: PathBuf = paths::home().join("pasted");
    std::fs::create_dir_all(&folder).ok()?;
    let extension = image.format().mime_type().rsplit('/').next().unwrap_or("png");
    let path = folder.join(format!("{:x}.{extension}", image.id()));
    std::fs::write(&path, image.bytes()).ok()?;
    Some(quote(&path.to_string_lossy()))
}
