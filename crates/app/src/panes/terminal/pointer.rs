//! The mouse over a terminal: selecting, scrolling and opening links, or handed to a program that wants it.

use casterm_proto::Request;
use casterm_term::{Button, KeyAction, Link, MouseAction, MouseInput};
use gpui_kit::*;

use super::{TerminalView, keys};
use crate::window::config::Config;
use crate::window::windows;

/// Who has a button that is held.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Held {
    Program,
    Selection,
}

const SCROLL_LINES: f32 = 3.0;

impl TerminalView {
    pub fn listen(view: &Entity<Self>, hitbox: &Hitbox, window: &mut Window) {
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

    /// A place in the window as device pixels in the grid.
    fn in_grid(&self, position: Point<Pixels>) -> (f32, f32) {
        let place = position - self.grid.origin;
        (f32::from(place.x) * self.scale, f32::from(place.y) * self.scale)
    }

    fn mouse_input(
        &self,
        action: MouseAction,
        button: Option<Button>,
        modifiers: Modifiers,
        at: Point<Pixels>,
    ) -> MouseInput {
        let (x, y) = self.in_grid(at);
        MouseInput { action, button, mods: keys::mods(modifiers), x, y }
    }

    /// Tells the program about the mouse, some times over.
    fn tell(&mut self, input: MouseInput, times: usize) {
        let bytes = self.engine.as_mut().and_then(|engine| engine.encode_mouse(input).ok()).unwrap_or_default();
        self.send(bytes.repeat(times));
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
            self.held = Some((event.button, Held::Program));
            return self.tell(input, 1);
        }
        match event.button {
            MouseButton::Left => {
                let _ = engine.select_start(input.x.into(), input.y.into(), event.click_count);
                self.held = Some((event.button, Held::Selection));
            }
            MouseButton::Middle => self.paste(cx),
            _ => {}
        }
        cx.notify();
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some((button, held)) = self.held.take_if(|(button, _)| *button == event.button) else { return };
        let input = self.mouse_input(MouseAction::Release, keys::button(button), event.modifiers, event.position);
        match held {
            Held::Program => self.tell(input, 1),
            Held::Selection => self.with_engine(cx, |engine| {
                let _ = engine.select_end(input.x.into(), input.y.into());
            }),
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, hovered: bool, cx: &mut Context<Self>) {
        let link = (hovered && event.modifiers.platform).then(|| self.link_at(event.position)).flatten();
        if link != self.hovered_link {
            self.hovered_link = link;
            cx.notify();
        }
        let button = event.pressed_button.and_then(keys::button);
        let input = self.mouse_input(MouseAction::Motion, button, event.modifiers, event.position);
        let Some(engine) = &mut self.engine else { return };
        match self.held {
            Some((_, Held::Selection)) => {
                // Past an edge the view follows the mouse.
                let height = f32::from(engine.size().rows) * f32::from(engine.size().cell.1);
                if input.y < 0.0 {
                    engine.scroll(-1);
                } else if input.y > height {
                    engine.scroll(1);
                }
                let _ = engine.select_drag(input.x.into(), input.y.into(), event.modifiers.alt);
                cx.notify();
            }
            held if (held.is_some() || hovered) && engine.wants_mouse() && !event.modifiers.shift => {
                self.tell(input, 1);
            }
            _ => {}
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(engine) = &mut self.engine else { return };
        let row = f32::from(engine.size().cell.1) / self.scale;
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
        let (up, times) = (rows > 0.0, rows.abs() as usize);
        if engine.wants_mouse() && !event.modifiers.shift {
            let button = if up { Button::Four } else { Button::Five };
            let input = self.mouse_input(MouseAction::Press, Some(button), event.modifiers, event.position);
            self.tell(input, times);
        } else if engine.full_screen() {
            // A pager that does not listen to the mouse scrolls with the arrows.
            let key = Keystroke { key: if up { "up" } else { "down" }.into(), ..Keystroke::default() };
            let once = engine.encode_key(&keys::press(&key, false, KeyAction::Press, true)).unwrap_or_default();
            self.send(once.repeat(times));
        } else {
            engine.scroll(-rows as isize);
            cx.notify();
        }
    }

    fn link_at(&self, position: Point<Pixels>) -> Option<Link> {
        let engine = self.engine.as_ref()?;
        let ((x, y), size) = (self.in_grid(position), engine.size());
        let (col, row) = (x / f32::from(size.cell.0), y / f32::from(size.cell.1));
        let inside = col >= 0.0 && row >= 0.0 && col < f32::from(size.cols) && row < f32::from(size.rows);
        engine.link_at(col as u16, row as u16).filter(|_| inside)
    }

    /// Opens a link beside the terminal, or a website in the system's browser when the user wants it there.
    fn open(&self, link: &Link, elsewhere: bool, cx: &mut App) {
        let website = link.target.starts_with("http");
        let local = link.target.contains("://localhost") || link.target.contains("://127.0.0.1");
        if website && (elsewhere || !local && !cx.global::<Config>().window.open_links) {
            return cx.open_url(&link.target);
        }
        let target = link.target.clone();
        windows::open(Request::Open { target, line: None, pane: Some(self.pane), cwd: None, background: false }, cx);
    }
}
