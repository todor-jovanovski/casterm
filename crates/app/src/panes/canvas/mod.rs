//! The canvas pane: a drawing the user and agents share. It is an Excalidraw file, so what an agent draws shows at once
//! and the drawing opens in Excalidraw too.

mod paint;

use std::path::PathBuf;
use std::time::Duration;

use casterm_paper::canvas::{Element, Scene, Shape};
use casterm_proto::request::Paper;
use casterm_proto::{PaneId, Request, paths};
use gpui_kit::assets::IconName;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::ui::{Looks, icon_button};
use crate::window::hub::{ask, fail, tell_agent_near};

pub struct CanvasPane {
    pane: PaneId,
    path: PathBuf,
    scene: Scene,
    /// The scene as its file has it, or had when it was last read or written.
    saved: Scene,
    tool: Tool,
    color: usize,
    filled: bool,
    selected: Vec<String>,
    /// What the mouse does while its button is down.
    gesture: Option<Gesture>,
    /// The text being written, with the element it is.
    writing: Option<(String, Entity<TextareaState>, Subscription)>,
    /// Scenes before each change, for undoing.
    past: Vec<Scene>,
    future: Vec<Scene>,
    /// The place in the drawing at the pane's corner, and how large it is drawn.
    origin: Point<f32>,
    zoom: f32,
    bounds: Bounds<Pixels>,
    fitted: bool,
    focus: FocusHandle,
    _watch: Task<()>,
    _quits: Subscription,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Select,
    Hand,
    Draw(Shape),
}

enum Gesture {
    /// Makes a new element larger from where it began.
    Make {
        id: String,
        from: Point<f32>,
    },
    Move {
        last: Point<f32>,
    },
    Resize {
        id: String,
    },
    Pan {
        last: Point<Pixels>,
    },
    /// Selects what is in a box.
    Box {
        from: Point<f32>,
        to: Point<f32>,
    },
}

/// Colors by their Excalidraw names' values, for strokes, with the fill that goes with each.
const COLORS: [(&str, &str); 7] = [
    ("#1e1e1e", "#e9ecef"),
    ("#e03131", "#ffc9c9"),
    ("#e8590c", "#ffd8a8"),
    ("#2f9e44", "#b2f2bb"),
    ("#1971c2", "#a5d8ff"),
    ("#9c36b5", "#eebefa"),
    ("#f08c00", "#ffec99"),
];
const TOOLS: [(Tool, IconName, &str, &str); 9] = [
    (Tool::Select, IconName::MousePointer2, "Select", "v"),
    (Tool::Hand, IconName::Hand, "Move the view", "h"),
    (Tool::Draw(Shape::Rectangle), IconName::Square, "Rectangle", "r"),
    (Tool::Draw(Shape::Ellipse), IconName::Circle, "Ellipse", "o"),
    (Tool::Draw(Shape::Diamond), IconName::Diamond, "Diamond", "d"),
    (Tool::Draw(Shape::Arrow), IconName::MoveUpRight, "Arrow", "a"),
    (Tool::Draw(Shape::Line), IconName::Minus, "Line", "l"),
    (Tool::Draw(Shape::Freedraw), IconName::Pencil, "Pencil", "p"),
    (Tool::Draw(Shape::Text), IconName::Type, "Text", "t"),
];
const MOST_UNDOS: usize = 100;
/// The square by which an element is resized.
const HANDLE: f32 = 9.0;
const SETTLES: Duration = Duration::from_millis(40);

impl CanvasPane {
    pub fn new(pane: PaneId, path: PathBuf, cx: &mut Context<Self>) -> Self {
        // Watched from the start, so its folder must be there.
        let _ = path.parent().map(std::fs::create_dir_all);
        let this = cx.weak_entity();
        let watch = crate::watch::file(&path, SETTLES, cx, move |cx| {
            let _ = this.update(cx, |this, cx| this.sync(cx));
        });
        let mut canvas = Self {
            pane,
            path,
            scene: Scene::default(),
            saved: Scene::default(),
            tool: Tool::Select,
            color: 0,
            filled: false,
            selected: Vec::new(),
            gesture: None,
            writing: None,
            past: Vec::new(),
            future: Vec::new(),
            origin: point(-40.0, -40.0),
            zoom: 1.0,
            bounds: Bounds::default(),
            fitted: false,
            focus: cx.focus_handle(),
            _watch: watch,
            _quits: cx.on_app_quit(|this, cx| {
                this.finish_writing(cx);
                async {}
            }),
        };
        canvas.sync(cx);
        canvas
    }

    /// Takes in what others drew, and writes what the user did, once they are done with it.
    fn sync(&mut self, cx: &mut Context<Self>) {
        if self.gesture.is_some() || self.writing.is_some() {
            return;
        }
        let theirs = match Scene::load(&self.path) {
            Ok(theirs) => theirs,
            Err(error) => return fail(format!("{error:#}"), cx),
        };
        if theirs != self.saved {
            self.remember();
            self.scene.merge(&self.saved, theirs.clone());
        }
        if theirs != self.scene
            && let Err(error) = self.scene.save(&self.path)
        {
            fail(format!("{error:#}"), cx);
        }
        self.saved.clone_from(&self.scene);
        cx.notify();
    }

    /// Keeps the scene as it is, to come back to.
    fn remember(&mut self) {
        self.past.push(self.scene.clone());
        self.future.clear();
        if self.past.len() > MOST_UNDOS {
            self.past.remove(0);
        }
    }

    fn step_back(&mut self, forward: bool, cx: &mut Context<Self>) {
        let (from, to) = if forward { (&mut self.future, &mut self.past) } else { (&mut self.past, &mut self.future) };
        if let Some(scene) = from.pop() {
            to.push(std::mem::replace(&mut self.scene, scene));
            self.selected.clear();
            self.sync(cx);
        }
    }

    fn in_scene(&self, position: Point<Pixels>) -> Point<f32> {
        let place = position - self.bounds.origin;
        point(f32::from(place.x) / self.zoom + self.origin.x, f32::from(place.y) / self.zoom + self.origin.y)
    }

    fn on_screen(&self, x: f32, y: f32) -> Point<Pixels> {
        self.bounds.origin + point(px((x - self.origin.x) * self.zoom), px((y - self.origin.y) * self.zoom))
    }

    fn element_at(&self, at: Point<f32>) -> Option<String> {
        let reach = 6.0 / self.zoom;
        let found = self.scene.visible().rev().find(|element| element.is_at(at.x, at.y, reach))?;
        // A shape's text stands for the shape.
        Some(found.container_id.clone().unwrap_or_else(|| found.id.clone()))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        // Or the pane would take the focus again from a text this begins.
        window.prevent_default();
        let at = self.in_scene(event.position);
        if event.button == MouseButton::Middle || self.tool == Tool::Hand {
            self.gesture = Some(Gesture::Pan { last: event.position });
            return;
        }
        match self.tool {
            Tool::Select => {
                if let [only] = self.selected.as_slice()
                    && self.scene.element(only).is_some_and(|it| {
                        let [.., right, bottom] = it.bounds();
                        (at.x - right).abs() < HANDLE / self.zoom && (at.y - bottom).abs() < HANDLE / self.zoom
                    })
                {
                    let id = only.clone();
                    self.remember();
                    self.gesture = Some(Gesture::Resize { id });
                    return;
                }
                let hit = self.element_at(at);
                if event.click_count == 2 {
                    return self.write(hit, at, window, cx);
                }
                match hit {
                    Some(id) => {
                        if event.modifiers.shift {
                            self.selected.push(id);
                        } else if !self.selected.contains(&id) {
                            self.selected = vec![id];
                        }
                        self.remember();
                        self.gesture = Some(Gesture::Move { last: at });
                    }
                    None => {
                        self.selected.clear();
                        self.gesture = Some(Gesture::Box { from: at, to: at });
                    }
                }
            }
            Tool::Draw(Shape::Text) => self.write(None, at, window, cx),
            Tool::Draw(shape) => {
                self.remember();
                let (stroke, fill) = COLORS[self.color];
                let id = new_id();
                self.scene.put(Element {
                    id: id.clone(),
                    shape,
                    x: at.x,
                    y: at.y,
                    points: if matches!(shape, Shape::Freedraw | Shape::Line | Shape::Arrow) {
                        vec![[0.0, 0.0]]
                    } else {
                        Vec::new()
                    },
                    stroke_color: Some(stroke.into()),
                    background_color: Some(if self.filled { fill } else { "transparent" }.into()),
                    ..Element::default()
                });
                self.gesture = Some(Gesture::Make { id, from: at });
            }
            Tool::Hand => {}
        }
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.in_scene(event.position);
        let square = event.modifiers.shift;
        let zoom = self.zoom;
        let change = |scene: &mut Scene, id: &str, change: &dyn Fn(&mut Element)| {
            if let Some(element) = scene.elements.iter_mut().find(|element| element.id == id) {
                change(element);
            }
            scene.settle(id);
        };
        match &mut self.gesture {
            None => return,
            Some(Gesture::Pan { last }) => {
                let moved = event.position - *last;
                *last = event.position;
                self.origin.x -= f32::from(moved.x) / zoom;
                self.origin.y -= f32::from(moved.y) / zoom;
            }
            Some(Gesture::Box { to, .. }) => *to = at,
            Some(Gesture::Move { last }) => {
                let (dx, dy) = (at.x - last.x, at.y - last.y);
                *last = at;
                for id in self.selected.clone() {
                    change(&mut self.scene, &id, &|element| {
                        element.x += dx;
                        element.y += dy;
                    });
                }
            }
            Some(Gesture::Resize { id }) => {
                let id = id.clone();
                change(&mut self.scene, &id, &|element| {
                    if let (true, Some(last)) = (element.is_line(), element.points.last_mut()) {
                        *last = [at.x - element.x, at.y - element.y];
                    } else {
                        element.width = (at.x - element.x).max(8.0);
                        element.height = if square { element.width } else { (at.y - element.y).max(8.0) };
                    }
                });
            }
            Some(Gesture::Make { id, from }) => {
                let (id, from) = (id.clone(), *from);
                change(&mut self.scene, &id, &|element| match element.shape {
                    Shape::Freedraw => element.points.push([at.x - element.x, at.y - element.y]),
                    Shape::Line | Shape::Arrow => {
                        element.points = vec![[0.0, 0.0], [at.x - element.x, at.y - element.y]];
                    }
                    _ => {
                        let (width, height) = ((at.x - from.x).abs(), (at.y - from.y).abs());
                        element.width = width;
                        element.height = if square { width } else { height };
                        element.x = from.x.min(at.x);
                        element.y = from.y.min(at.y);
                    }
                });
            }
        }
        cx.notify();
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        match self.gesture.take() {
            Some(Gesture::Make { id, .. }) => {
                let tiny = self.scene.element(&id).is_some_and(|element| {
                    let [left, top, right, bottom] = element.bounds();
                    right - left < 3.0 && bottom - top < 3.0
                });
                if tiny {
                    // A click, not a drawing.
                    self.scene = self.past.pop().unwrap_or_default();
                    return self.sync(cx);
                }
                self.join_ends(&id);
                if self.tool != Tool::Draw(Shape::Freedraw) {
                    self.tool = Tool::Select;
                    self.selected = vec![id];
                }
                self.sync(cx);
            }
            Some(Gesture::Box { from, to }) => {
                let (left, right) = (from.x.min(to.x), from.x.max(to.x));
                let (top, bottom) = (from.y.min(to.y), from.y.max(to.y));
                let inside = |element: &&Element| {
                    let [x0, y0, x1, y1] = element.bounds();
                    x0 >= left && x1 <= right && y0 >= top && y1 <= bottom && element.container_id.is_none()
                };
                self.selected = self.scene.visible().filter(inside).map(|element| element.id.clone()).collect();
                self.sync(cx);
            }
            Some(Gesture::Move { .. } | Gesture::Resize { .. }) => {
                if self.past.last() == Some(&self.scene) {
                    self.past.pop();
                }
                self.sync(cx);
            }
            Some(Gesture::Pan { .. }) => self.sync(cx),
            None => {}
        }
    }

    /// Ties an arrow to the shapes it was drawn from and to, so it follows them.
    fn join_ends(&mut self, id: &str) {
        let Some(arrow) = self.scene.element(id).filter(|it| it.shape == Shape::Arrow).cloned() else { return };
        let shape_at = |[x, y]: [f32; 2]| {
            let shapes = self.scene.visible().filter(|it| !it.is_line() && it.shape != Shape::Text);
            shapes.rev().find(|it| it.is_at(arrow.x + x, arrow.y + y, 8.0)).map(|it| it.id.clone())
        };
        let start = arrow.points.first().and_then(|point| shape_at(*point));
        let end = arrow.points.last().and_then(|point| shape_at(*point)).filter(|end| Some(end) != start.as_ref());
        if start.is_some() || end.is_some() {
            self.scene.tie(id, start, end);
        }
    }

    /// Writes a text at a place, or in the shape or text that is there.
    fn write(&mut self, on: Option<String>, at: Point<f32>, window: &mut Window, cx: &mut Context<Self>) {
        self.remember();
        let text = on.as_ref().and_then(|id| {
            let of = |it: &&Element| it.shape == Shape::Text && (it.id == *id || it.container_id.as_ref() == Some(id));
            self.scene.visible().find(of).cloned()
        });
        let text = text.unwrap_or_else(|| Element {
            id: new_id(),
            shape: Shape::Text,
            x: at.x,
            y: at.y - Element::default().text_size() / 2.0,
            stroke_color: Some(COLORS[self.color].0.into()),
            container_id: on.filter(|id| self.scene.element(id).is_some_and(|it| !it.is_line())),
            ..Element::default()
        });
        let id = text.id.clone();
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 12).default_value(text.text.clone()));
        input.update(cx, |input, cx| input.focus(window, cx));
        self.scene.put(text);
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            // The window loses the focus too, as while something is copied from another app.
            if matches!(event, InputEvent::Blur) && window.is_window_active() {
                this.finish_writing(cx);
            }
        });
        self.writing = Some((id, input, events));
        self.tool = Tool::Select;
        cx.notify();
    }

    /// Keeps what was written, in the drawing.
    pub fn finish_writing(&mut self, cx: &mut Context<Self>) {
        let Some((id, input, _)) = self.writing.take() else { return };
        let words = input.read(cx).value().trim().to_owned();
        if words.is_empty() {
            self.scene.erase(&[id]);
        } else if let Some(text) = self.scene.elements.iter_mut().find(|element| element.id == id) {
            text.text.clone_from(&words);
            text.rest.insert("originalText".into(), words.into());
            text.fit_text();
            if let Some(container) = text.container_id.clone() {
                text.rest.insert("textAlign".into(), "center".into());
                self.scene.settle(&container);
            }
        }
        self.sync(cx);
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(20.0));
        if event.modifiers.platform || event.modifiers.control {
            // Zooms around the mouse.
            let under = self.in_scene(event.position);
            self.zoom = (self.zoom * (1.0 + f32::from(delta.y) / 300.0)).clamp(0.1, 8.0);
            let now = self.in_scene(event.position);
            self.origin = point(self.origin.x + under.x - now.x, self.origin.y + under.y - now.y);
        } else {
            self.origin.x -= f32::from(delta.x) / self.zoom;
            self.origin.y -= f32::from(delta.y) / self.zoom;
        }
        cx.notify();
    }

    /// Shows the whole drawing.
    fn fit(&mut self) {
        let Some([left, top, right, bottom]) = self.scene.bounds() else { return };
        let (width, height) = (f32::from(self.bounds.size.width), f32::from(self.bounds.size.height));
        let margin = 60.0;
        self.zoom = ((width - margin) / (right - left).max(1.0))
            .min((height - margin) / (bottom - top).max(1.0))
            .clamp(0.1, 1.5);
        self.origin = point(
            f32::midpoint(left, right) - width / self.zoom / 2.0,
            f32::midpoint(top, bottom) - height / self.zoom / 2.0,
        );
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing.is_some() {
            if event.keystroke.key == "escape" {
                self.finish_writing(cx);
                self.focus.focus(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        let Keystroke { key, modifiers, .. } = &event.keystroke;
        match (key.as_str(), modifiers.platform) {
            ("backspace" | "delete", _) if !self.selected.is_empty() => {
                self.remember();
                let selected = std::mem::take(&mut self.selected);
                self.scene.erase(&selected);
                self.sync(cx);
            }
            ("z", true) => self.step_back(modifiers.shift, cx),
            ("a", true) => {
                self.selected =
                    self.scene.visible().filter(|it| it.container_id.is_none()).map(|it| it.id.clone()).collect();
            }
            ("escape", _) => {
                self.selected.clear();
                self.tool = Tool::Select;
            }
            (key, false) => match TOOLS.iter().find(|(.., chord)| *chord == key) {
                Some((tool, ..)) => self.tool = *tool,
                None if key == "1" => self.fit(),
                None => return,
            },
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn set_color(&mut self, color: usize, cx: &mut Context<Self>) {
        self.color = color;
        if !self.selected.is_empty() {
            self.remember();
            for element in self.scene.elements.iter_mut().filter(|it| self.selected.contains(&it.id)) {
                element.stroke_color = Some(COLORS[color].0.into());
                if element.background_color.as_deref().is_some_and(|fill| fill != "transparent") {
                    element.background_color = Some(COLORS[color].1.into());
                }
            }
            self.sync(cx);
        }
        cx.notify();
    }

    /// Hands the drawing to the session's agent: its picture to look at, and its file to change.
    fn send_to_agent(&self, cx: &mut Context<Self>) {
        let (pane, path) = (self.pane, self.path.clone());
        let image = ask(Request::CanvasImage { paper: Paper { path: Some(path.clone()), cwd: None } }, cx);
        cx.spawn(async move |_, cx| {
            let answer = image.await;
            cx.update(|cx| match answer {
                Ok(answer) => {
                    let (picture, file) = (answer["image"].as_str().unwrap_or_default(), paths::short(&path));
                    let words = format!(
                        "Look at my drawing: {picture} (its elements are in {file}, and `casterm draw --path` adds to it) "
                    );
                    tell_agent_near(pane, words, cx);
                }
                Err(error) => fail(error, cx),
            });
        })
        .detach();
    }

    fn render_tools(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tools = TOOLS.map(|(tool, icon, name, chord)| {
            icon_button(name, icon, format!("{name} ({chord})"))
                .small()
                .when(self.tool == tool, |button| button.secondary())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.tool = tool;
                    this.focus.focus(window, cx);
                    cx.notify();
                }))
        });
        let colors = (0..COLORS.len()).map(|index| {
            div()
                .id(("color", index))
                .size(px(16.0))
                .rounded_full()
                .cursor_pointer()
                .bg(paint::ink(COLORS[index].0, cx))
                .when(self.color == index, |dot| dot.border_2().border_color(cx.theme().primary))
                .on_click(cx.listener(move |this, _, _, cx| this.set_color(index, cx)))
        });
        h_flex()
            .absolute()
            .top_3()
            .left(px(12.0))
            .gap_1()
            .p_1()
            .floating(cx)
            .children(tools)
            .child(div().w(px(1.0)).h(px(18.0)).bg(cx.theme().border))
            .child(h_flex().px_1().gap_1p5().children(colors))
            .child(
                icon_button("fill", IconName::PaintBucket, "Fill new shapes")
                    .small()
                    .when(self.filled, |button| button.secondary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.filled = !this.filled;
                        cx.notify();
                    })),
            )
            .child(icon_button("fit", IconName::Maximize, "Show everything (1)").small().on_click(cx.listener(
                |this, _, _, cx| {
                    this.fit();
                    cx.notify();
                },
            )))
            .child(div().w(px(1.0)).h(px(18.0)).bg(cx.theme().border))
            .child(
                Button::new("send")
                    .small()
                    .ghost()
                    .icon(Icon::new(IconName::Send))
                    .label("Send to agent")
                    .on_click(cx.listener(|this, _, _, cx| this.send_to_agent(cx))),
            )
    }

    fn render_writing(&self) -> Option<impl IntoElement + use<>> {
        let (id, input, _) = self.writing.as_ref()?;
        let element = self.scene.element(id)?;
        let place = element.container_id.as_ref().and_then(|id| self.scene.element(id)).unwrap_or(element);
        let at = self.on_screen(place.x, place.y) - self.bounds.origin;
        let width = px((place.width * self.zoom).max(220.0));
        Some(div().absolute().left(at.x).top(at.y).w(width).child(Textarea::new(input)))
    }
}

fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_micros();
    format!("u{now:x}{:x}", LAST.fetch_add(1, Ordering::Relaxed))
}

impl Focusable for CanvasPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CanvasPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let painted = cx.entity();
        let cursor = match self.tool {
            Tool::Hand => CursorStyle::OpenHand,
            Tool::Select => CursorStyle::Arrow,
            Tool::Draw(_) => CursorStyle::Crosshair,
        };
        v_flex()
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(
                div()
                    .id("canvas")
                    .size_full()
                    .cursor(cursor)
                    .on_prepaint(move |bounds, _, cx| {
                        this.update(cx, |this, _| {
                            this.bounds = bounds;
                            if !std::mem::replace(&mut this.fitted, true) {
                                this.fit();
                            }
                        });
                    })
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                    .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
                    .on_mouse_move(cx.listener(Self::mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
                    .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
                    .on_scroll(cx.listener(Self::scroll))
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, (), window, cx| {
                                painted.update(cx, |this, cx| {
                                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                                        this.paint(window, cx);
                                    });
                                });
                            },
                        )
                        .size_full(),
                    ),
            )
            .children(self.render_writing())
            .child(self.render_tools(cx))
    }
}
