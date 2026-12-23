//! Drawings in Excalidraw's file format, which agents know by heart and Excalidraw itself opens.
//!
//! Casterm reads and changes only the fields below and keeps every other one as it found it. An agent may give a
//! sketch of an element, with a label instead of a bound text and an arrow that names the shapes it joins;
//! [`Scene::draw`] completes it.

use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

mod image;

pub use image::{arrow_head, png, svg};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    #[serde(default)]
    pub elements: Vec<Element>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    #[default]
    Rectangle,
    Ellipse,
    Diamond,
    Arrow,
    Line,
    Freedraw,
    Text,
    /// Images, frames and what Excalidraw adds later: kept, not drawn.
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Element {
    pub id: String,
    #[serde(rename = "type")]
    pub shape: Shape,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// A line's points, from the element's place.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<[f32; 2]>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f32>,
    pub stroke_color: Option<String>,
    pub background_color: Option<String>,
    pub stroke_width: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stroke_style: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    /// The shape a text is written in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_binding: Option<Binding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_binding: Option<Binding>,
    pub is_deleted: bool,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Binding {
    pub element_id: String,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

pub const FONT_SIZE: f32 = 20.0;
/// Excalidraw's line height, and the width of an average letter, both as shares of the font size.
pub const LINE_HEIGHT: f32 = 1.25;
const LETTER_WIDTH: f32 = 0.56;
/// The space between an arrow and the shape it points at.
const ARROW_GAP: f32 = 6.0;

impl Element {
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    fn center(&self) -> [f32; 2] {
        [self.x + self.width / 2.0, self.y + self.height / 2.0]
    }

    pub fn is_line(&self) -> bool {
        matches!(self.shape, Shape::Arrow | Shape::Line | Shape::Freedraw)
    }

    /// The element's box, which a line that runs left or up reaches beyond its own place.
    pub fn bounds(&self) -> [f32; 4] {
        if !self.is_line() || self.points.is_empty() {
            return [self.x, self.y, self.right(), self.bottom()];
        }
        self.points.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |[left, top, right, bottom], [x, y]| {
            [left.min(self.x + x), top.min(self.y + y), right.max(self.x + x), bottom.max(self.y + y)]
        })
    }

    /// Whether a point is on the element, within a distance of its outline for a line.
    pub fn is_at(&self, x: f32, y: f32, reach: f32) -> bool {
        let [left, top, right, bottom] = self.bounds();
        let in_box = x >= left - reach && x <= right + reach && y >= top - reach && y <= bottom + reach;
        if !in_box || !self.is_line() {
            return in_box;
        }
        self.points.windows(2).any(|pair| {
            let ([ax, ay], [bx, by]) = (pair[0], pair[1]);
            let (ax, ay, bx, by) = (ax + self.x, ay + self.y, bx + self.x, by + self.y);
            let length = (bx - ax).powi(2) + (by - ay).powi(2);
            let along = if length == 0.0 {
                0.0
            } else {
                (((x - ax) * (bx - ax) + (y - ay) * (by - ay)) / length).clamp(0.0, 1.0)
            };
            ((ax + along * (bx - ax) - x).powi(2) + (ay + along * (by - ay) - y).powi(2)).sqrt() <= reach
        })
    }

    /// Gives a text element the size its text takes.
    pub fn fit_text(&mut self) {
        let size = self.font_size.unwrap_or(FONT_SIZE);
        let widest = self.text.lines().map(|line| line.chars().count()).max().unwrap_or(0);
        self.width = widest as f32 * size * LETTER_WIDTH;
        self.height = self.text.lines().count().max(1) as f32 * size * LINE_HEIGHT;
    }

    /// Fills in what Excalidraw expects of every element.
    fn complete(&mut self, seed: usize) {
        if self.id.is_empty() {
            self.id = format!("casterm-{seed}");
        }
        self.stroke_color.get_or_insert_with(|| "#1e1e1e".into());
        self.background_color.get_or_insert_with(|| "transparent".into());
        self.stroke_width.get_or_insert(2.0);
        self.opacity.get_or_insert(100.0);
        self.stroke_style.get_or_insert_with(|| "solid".into());
        let mut default = |name: &str, value: Value| {
            self.rest.entry(name).or_insert(value);
        };
        default("angle", json!(0));
        default("fillStyle", json!("solid"));
        default("roughness", json!(0));
        default("seed", json!(seed));
        default("version", json!(1));
        default("versionNonce", json!(seed));
        default("groupIds", json!([]));
        default("boundElements", json!([]));
        default("frameId", Value::Null);
        default("link", Value::Null);
        default("locked", json!(false));
        default("updated", json!(1));
        match self.shape {
            Shape::Text => {
                default("fontFamily", json!(2));
                default("textAlign", json!("left"));
                default("verticalAlign", json!("top"));
                default("lineHeight", json!(LINE_HEIGHT));
                let text = self.text.clone();
                default("originalText", json!(text));
                self.font_size.get_or_insert(FONT_SIZE);
                if self.width == 0.0 {
                    self.fit_text();
                }
            }
            Shape::Arrow => {
                default("startArrowhead", Value::Null);
                default("endArrowhead", json!("arrow"));
                default("elbowed", json!(false));
            }
            Shape::Freedraw => default("simulatePressure", json!(true)),
            Shape::Rectangle => default("roundness", json!({ "type": 3 })),
            _ => {}
        }
        if self.is_line() && self.points.is_empty() {
            self.points = vec![[0.0, 0.0], [self.width, self.height]];
        }
        if self.is_line() {
            let [left, top, right, bottom] = self.bounds();
            (self.width, self.height) = (right - left, bottom - top);
        }
    }
}

impl Scene {
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) if text.trim().is_empty() => Ok(Self::default()),
            Ok(text) => {
                serde_json::from_str(&text).with_context(|| format!("{} is no Excalidraw file", path.display()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let mut scene = self.clone();
        let mut default = |name: &str, value: Value| {
            scene.rest.entry(name).or_insert(value);
        };
        default("type", json!("excalidraw"));
        default("version", json!(2));
        default("source", json!("casterm"));
        default("appState", json!({ "viewBackgroundColor": "#ffffff" }));
        default("files", json!({}));
        crate::folder::write(path, &serde_json::to_string_pretty(&scene)?)
            .with_context(|| format!("cannot write {}", path.display()))
    }

    pub fn element(&self, id: &str) -> Option<&Element> {
        self.elements.iter().find(|element| element.id == id)
    }

    pub fn visible(&self) -> impl DoubleEndedIterator<Item = &Element> {
        self.elements.iter().filter(|element| !element.is_deleted)
    }

    /// Adds elements, or replaces those with the same id, completing sketches, and answers with their ids.
    pub fn draw(&mut self, sketches: Value) -> Result<Vec<String>> {
        let sketches = match sketches {
            Value::Array(sketches) => sketches,
            sketch @ Value::Object(_) => vec![sketch],
            _ => anyhow::bail!("elements are a JSON array of Excalidraw elements"),
        };
        ensure!(!sketches.is_empty(), "there are no elements to draw");
        let mut ids = Vec::new();
        let mut joints = Vec::new();
        for mut sketch in sketches {
            let mut take = |name: &str| sketch.as_object_mut().and_then(|sketch| sketch.remove(name));
            let (label, start, end) = (take("label"), take("start"), take("end"));
            let mut element: Element = serde_json::from_value(sketch).context("this is no Excalidraw element")?;
            element.complete(self.elements.len() + 1);
            let id = element.id.clone();
            let joint = |end: Option<Value>| end.and_then(|end| Some(end.get("id")?.as_str()?.to_owned()));
            joints.push((id.clone(), joint(start), joint(end)));
            self.put(element);
            if let Some(label) = label {
                self.label(&id, &label);
            }
            ids.push(id);
        }
        for (arrow, start, end) in joints {
            self.tie(&arrow, start, end);
        }
        Ok(ids)
    }

    pub fn put(&mut self, mut element: Element) {
        element.complete(self.elements.len() + 1);
        match self.elements.iter_mut().find(|old| old.id == element.id) {
            Some(old) => *old = element,
            None => self.elements.push(element),
        }
    }

    /// Takes elements away with the texts in them; `*` takes everything.
    pub fn erase(&mut self, ids: &[String]) {
        let all = ids.iter().any(|id| id == "*");
        let erased = |id: &String| all || ids.contains(id);
        self.elements.retain(|element| !erased(&element.id) && !element.container_id.as_ref().is_some_and(erased));
    }

    /// Writes a text in the middle of a shape, or on a line.
    fn label(&mut self, id: &str, label: &Value) {
        let text = label.as_str().or_else(|| label.get("text")?.as_str()).unwrap_or_default().to_owned();
        let Some(shape) = self.elements.iter_mut().find(|element| element.id == id) else { return };
        let label_id = format!("{id}-label");
        shape.rest.insert("boundElements".into(), json!([{ "id": label_id, "type": "text" }]));
        let mut element = Element {
            id: label_id,
            shape: Shape::Text,
            text,
            font_size: label.get("fontSize").and_then(Value::as_f64).map(|size| size as f32),
            stroke_color: label
                .get("strokeColor")
                .and_then(Value::as_str)
                .map(Into::into)
                .or(shape.stroke_color.clone()),
            container_id: Some(id.to_owned()),
            ..Element::default()
        };
        element.rest.insert("textAlign".into(), json!("center"));
        element.rest.insert("verticalAlign".into(), json!("middle"));
        self.put(element);
        self.settle(id);
    }

    /// Ties an arrow to the shapes at its ends.
    pub fn tie(&mut self, arrow: &str, start: Option<String>, end: Option<String>) {
        let bind = |id: Option<String>| {
            let mut rest = Map::new();
            rest.insert("focus".into(), json!(0));
            rest.insert("gap".into(), json!(ARROW_GAP));
            id.map(|element_id| Binding { element_id, rest })
        };
        let Some(element) = self.elements.iter_mut().find(|element| element.id == arrow) else { return };
        element.start_binding = bind(start.clone()).or(element.start_binding.take());
        element.end_binding = bind(end.clone()).or(element.end_binding.take());
        for shape in [start, end].into_iter().flatten() {
            if let Some(shape) = self.elements.iter_mut().find(|element| element.id == shape) {
                let bound = shape.rest.entry("boundElements").or_insert_with(|| json!([]));
                if !bound.is_array() {
                    *bound = json!([]);
                }
                if let Some(bound) = bound.as_array_mut()
                    && !bound.iter().any(|it| it["id"] == arrow)
                {
                    bound.push(json!({ "id": arrow, "type": "arrow" }));
                }
            }
        }
        self.route(arrow);
    }

    /// Runs a tied arrow between the edges of the shapes it joins.
    fn route(&mut self, arrow: &str) {
        let Some(element) = self.element(arrow) else { return };
        let end_of = |binding: &Option<Binding>| binding.as_ref().and_then(|binding| self.element(&binding.element_id));
        let (start, end) = (end_of(&element.start_binding), end_of(&element.end_binding));
        if start.is_none() && end.is_none() {
            return;
        }
        let first = [element.x, element.y];
        let last = element.points.last().map_or(first, |[x, y]| [element.x + x, element.y + y]);
        let from = start.map_or(first, Element::center);
        let to = end.map_or(last, Element::center);
        let begin = start.map_or(from, |shape| edge(shape, to));
        let finish = end.map_or(to, |shape| edge(shape, from));
        if let Some(element) = self.elements.iter_mut().find(|element| element.id == arrow) {
            (element.x, element.y) = (begin[0], begin[1]);
            element.points = vec![[0.0, 0.0], [finish[0] - begin[0], finish[1] - begin[1]]];
            let [left, top, right, bottom] = element.bounds();
            (element.width, element.height) = (right - left, bottom - top);
        }
        self.settle(arrow);
    }

    /// Puts a moved or resized element's text and arrows back in place.
    pub fn settle(&mut self, id: &str) {
        let Some(shape) = self.element(id) else { return };
        let (shape, is_arrow) = (shape.clone(), shape.shape == Shape::Arrow);
        for text in self.elements.iter_mut().filter(|text| text.container_id.as_deref() == Some(id)) {
            text.fit_text();
            let [left, top, right, bottom] = shape.bounds();
            text.x = f32::midpoint(left, right) - text.width / 2.0;
            text.y = f32::midpoint(top, bottom) - text.height / 2.0;
        }
        if is_arrow {
            return;
        }
        let tied = |binding: &Option<Binding>| binding.as_ref().is_some_and(|binding| binding.element_id == id);
        let arrows: Vec<String> = self
            .elements
            .iter()
            .filter(|element| tied(&element.start_binding) || tied(&element.end_binding))
            .map(|element| element.id.clone())
            .collect();
        arrows.iter().for_each(|arrow| self.route(arrow));
    }

    /// The box around everything drawn.
    pub fn bounds(&self) -> Option<[f32; 4]> {
        self.visible()
            .map(Element::bounds)
            .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
    }
}

/// Where the line from a shape's middle to a point leaves the shape, a little outside of it.
fn edge(shape: &Element, toward: [f32; 2]) -> [f32; 2] {
    let [cx, cy] = shape.center();
    let (dx, dy) = (toward[0] - cx, toward[1] - cy);
    let distance = dx.hypot(dy);
    if distance == 0.0 {
        return [cx, cy];
    }
    let (half_width, half_height) = (shape.width.max(1.0) / 2.0, shape.height.max(1.0) / 2.0);
    let reach = match shape.shape {
        Shape::Ellipse => 1.0 / (dx / half_width).hypot(dy / half_height),
        Shape::Diamond => 1.0 / (dx.abs() / half_width + dy.abs() / half_height),
        _ => (half_width / dx.abs().max(f32::EPSILON)).min(half_height / dy.abs().max(f32::EPSILON)),
    };
    let share = (reach + ARROW_GAP / distance).min(1.0);
    [cx + dx * share, cy + dy * share]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agents_sketch_becomes_labelled_shapes_and_an_arrow_between_their_edges() {
        let mut scene = Scene::default();
        let sketch = json!([
            { "type": "rectangle", "id": "a", "x": 0, "y": 0, "width": 100, "height": 60, "label": { "text": "API" } },
            { "type": "ellipse", "id": "b", "x": 300, "y": 0, "width": 100, "height": 60 },
            { "type": "arrow", "id": "ab", "x": 0, "y": 0, "start": { "id": "a" }, "end": { "id": "b" } },
        ]);
        assert_eq!(scene.draw(sketch).unwrap(), ["a", "b", "ab"]);
        let label = scene.element("a-label").unwrap();
        assert_eq!((label.text.as_str(), label.container_id.as_deref()), ("API", Some("a")));
        let arrow = scene.element("ab").unwrap();
        assert_eq!((arrow.x, arrow.y), (106.0, 30.0));
        assert_eq!(arrow.points[1], [188.0, 0.0]);

        let shape = scene.elements.iter_mut().find(|element| element.id == "b").unwrap();
        shape.y = 200.0;
        scene.settle("b");
        assert!(scene.element("ab").unwrap().points[1][1] > 100.0);
        scene.erase(&["a".into()]);
        assert!(scene.element("a-label").is_none());
    }

    #[test]
    fn fields_casterm_does_not_know_stay() {
        let text =
            r#"{"type":"excalidraw","elements":[{"id":"x","type":"image","fileId":"f","x":1}],"files":{"f":{}}}"#;
        let scene: Scene = serde_json::from_str(text).unwrap();
        let again = serde_json::to_value(&scene).unwrap();
        assert_eq!(again["elements"][0]["fileId"], "f");
        assert!(again["files"]["f"].is_object());
    }
}
