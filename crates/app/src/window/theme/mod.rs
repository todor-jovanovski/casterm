//! The window's look, made from a theme: every surface, control, syntax color and terminal color follows from fourteen
//! named colors, so a new theme is sixteen lines.

mod color;
mod palette;

use std::rc::Rc;

use casterm_proto::Request;
use casterm_proto::terminal::Colors;
use gpui_kit::component::{Theme, ThemeConfig};
use gpui_kit::*;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use self::color::Color;
pub use self::palette::{Fall, Inks, Lamp, Palette};
use super::config::{Appearance, Config};
use super::hub::request;

#[derive(Deserialize)]
struct Themes {
    themes: Vec<Palette>,
}

/// Colors the kit's theme has no name for.
#[derive(Clone, Copy)]
pub struct Tones {
    pub dark: bool,
    /// Behind the panes.
    pub ground: Fall<Hsla>,
    /// The panes the user is not in, and the one they are in.
    pub shade: Fall<Hsla>,
    pub lit: Fall<Hsla>,
    pub island: Fall<Hsla>,
    /// What floats over a pane, such as a menu.
    pub raised: Hsla,
    /// Words in the light and on the island.
    pub ink: Inks<Hsla>,
    /// Words in the shade and on the ground.
    pub cool: Inks<Hsla>,
    /// What programs write without a color of their own, in the light.
    pub plain: Hsla,
    /// The light the user's pane lies in, and what a thing hides of it.
    pub shine: Hsla,
    pub shadow: Hsla,
    pub asks: Lamp<Hsla>,
    pub works: Lamp<Hsla>,
    pub done: Lamp<Hsla>,
    pub failed: Lamp<Hsla>,
    /// The button with the answer that lets an agent go on.
    pub answer: Fall<Hsla>,
    pub answer_ink: Hsla,
    /// These lie over any surface: what is under the pointer, what is chosen, a line between things, a card, and a
    /// hollow.
    pub hover: Hsla,
    pub select: Hsla,
    pub line: Hsla,
    pub card: Hsla,
    pub well: Hsla,
}

impl Global for Tones {}

struct TerminalColors(Colors);

impl Global for TerminalColors {}

/// The colors programs in terminals can ask for.
pub fn terminal_colors(cx: &App) -> &Colors {
    &cx.global::<TerminalColors>().0
}

pub trait ActiveTones {
    fn tones(&self) -> &Tones;
}

impl ActiveTones for App {
    fn tones(&self) -> &Tones {
        self.global::<Tones>()
    }
}

/// Does something whenever another theme is put on, for a view that keeps colors.
pub fn on_change<T: 'static>(cx: &mut Context<T>, act: impl FnMut(&mut T, &mut Context<T>) + 'static) -> Subscription {
    cx.observe_global::<Tones>(act)
}

/// The themes there are, the user's before the built-in ones they replace.
pub fn all(config: &Config) -> Vec<Palette> {
    let mut themes = config.themes.clone();
    let built_in: Themes = toml::from_str(include_str!("themes.toml")).expect("the built-in themes");
    for theme in built_in.themes {
        if !themes.iter().any(|own| own.name == theme.name) {
            themes.push(theme);
        }
    }
    themes
}

pub fn is_light(config: &Config, name: &str) -> bool {
    all(config).iter().any(|theme| theme.name == name && !theme.is_dark())
}

/// Puts the configured theme on, for the light or the dark the window should have.
pub fn apply(config: &Config, window: Option<&Window>, cx: &mut App) {
    let system = window.map_or_else(|| cx.window_appearance(), |window| window.appearance());
    let dark = match config.window.appearance {
        Appearance::Dark => true,
        Appearance::Light => false,
        Appearance::System => matches!(system, WindowAppearance::Dark | WindowAppearance::VibrantDark),
    };
    let name = if dark { &config.window.theme } else { &config.window.light_theme };
    let themes = all(config);
    let fallback = if dark { "dusk" } else { "day" };
    let Some(palette) =
        themes.iter().find(|theme| theme.name == *name).or_else(|| themes.iter().find(|theme| theme.name == fallback))
    else {
        return;
    };
    palette.apply(config, cx);
    let colors = palette.terminal_colors();
    cx.set_global(TerminalColors(colors.clone()));
    request(Request::Colors(colors), cx);
}

/// A color as the kit reads it, of which a share shows.
fn faded(color: Color, share: f32) -> String {
    format!("{}{:02x}", color.hex(), (share * 255.0).round() as u8)
}

/// What lies on a color that is painted all over, such as the main button.
fn on(color: Color) -> Color {
    color.at(if color.lightness > 0.6 { 0.27 } else { 0.985 }, 0.55)
}

/// What is laid over a surface to make it stand out: some light in the dark, and some shade in the light.
fn veil(dark: bool) -> Color {
    rgb(if dark { 0xfeeadb } else { 0x505271 }).into()
}

impl Palette {
    fn apply(&self, config: &Config, cx: &mut App) {
        let theme: ThemeConfig = match serde_json::from_value(self.kit_theme(config)) {
            Ok(theme) => theme,
            Err(error) => return eprintln!("the theme {} is broken: {error}", self.name),
        };
        cx.set_global(self.tones());
        Theme::update(cx, |current| current.apply_config(&Rc::new(theme)));
    }

    fn tones(&self) -> Tones {
        let (light, dark) = (self.light(), self.is_dark());
        let over = |share: f32| Hsla::from(veil(dark)).opacity(share);
        let answers = light.asks.light;
        Tones {
            dark,
            ground: light.ground.map(Into::into),
            shade: light.shade.map(Into::into),
            lit: light.lit.map(Into::into),
            island: light.island.map(Into::into),
            raised: self.floats().into(),
            ink: light.ink.map(Into::into),
            cool: light.cool.map(Into::into),
            plain: self.text.into(),
            shine: rgb(if dark { 0xffd0b0 } else { 0xfff7d9 }).into(),
            shadow: rgba(if dark { 0x02030c8c } else { 0x57608b4d }).into(),
            asks: light.asks.map(Into::into),
            works: light.works.map(Into::into),
            done: light.done.map(Into::into),
            failed: light.failed.map(Into::into),
            answer: Fall { above: answers.at(0.89, 0.65), below: answers.at(0.82, 0.9) }.map(Into::into),
            answer_ink: answers.at(0.27, 0.42).into(),
            hover: over(0.07),
            select: over(0.12),
            line: over(if dark { 0.085 } else { 0.12 }),
            card: if dark { over(0.075) } else { white().opacity(0.9) },
            well: if dark { hsla(0.65, 0.33, 0.07, 0.5) } else { hsla(0.61, 0.21, 0.53, 0.1) },
        }
    }

    /// The color of menus and of what is dragged.
    fn floats(&self) -> Color {
        if self.is_dark() { self.raised } else { self.surface }
    }

    fn terminal_colors(&self) -> Colors {
        let (dark, hues, lit) = (self.is_dark(), self.hues(), self.light().lit);
        // The bright colors stand out a little more from the background.
        let bright = |color: Color| {
            let (end, share) = if dark { (255.0, 0.22) } else { (0.0, 0.18) };
            color.rgb().map(|channel| (f32::from(channel) + (end - f32::from(channel)) * share) as u8)
        };
        let (black, white) = if dark { (self.raised, self.text) } else { (self.text, hues.number) };
        let mut ansi = [[0; 3]; 16];
        (ansi[0], ansi[7], ansi[8]) = (black.rgb(), white.rgb(), hues.dim.rgb());
        ansi[15] = if dark { [255; 3] } else { hues.dim.rgb() };
        let colors = [hues.red, hues.green, hues.yellow, hues.blue, hues.magenta, hues.cyan];
        for (index, color) in colors.into_iter().enumerate() {
            (ansi[index + 1], ansi[index + 9]) = (color.rgb(), bright(color));
        }
        let background = lit.above.mixed(lit.below, 0.5).rgb();
        Colors { foreground: self.text.rgb(), background, cursor: hues.accent.rgb(), ansi, dark }
    }

    fn kit_theme(&self, config: &Config) -> Value {
        json!({
            "name": self.name,
            "mode": if self.is_dark() { "dark" } else { "light" },
            "font.size": config.window.interface_size,
            "mono_font.family": config.window.font,
            "mono_font.size": config.window.font_size,
            "radius": 7,
            "radius.lg": 10,
            "colors": self.kit_colors(),
            "highlight": self.highlight(),
        })
    }

    /// The colors of the kit's surfaces and controls that do not follow from others by its own rules.
    fn kit_colors(&self) -> Value {
        let (light, hues, dark) = (self.light(), self.hues(), self.is_dark());
        let over = |share| faded(veil(dark), share);
        json!({
            "background": light.lit.below.hex(),
            "foreground": light.ink.text.hex(),
            "border": over(if dark { 0.085 } else { 0.12 }),
            "muted.background": over(0.07),
            "muted.foreground": light.ink.soft.hex(),
            "primary.background": self.accent.hex(),
            "primary.foreground": on(self.accent).hex(),
            "secondary.background": over(0.09),
            "secondary.hover.background": over(0.14),
            "popover.background": self.floats().hex(),
            "caret": light.asks.light.hex(),
            "info.background": light.works.ink.hex(),
            "warning.background": light.asks.ink.hex(),
            "success.background": light.done.ink.hex(),
            "danger.background": light.failed.ink.hex(),
            "link": hues.blue.hex(),
            "ring": faded(light.asks.light, 0.6),
            "drop_target.background": faded(light.asks.light, 0.16),
            "list.active.background": over(0.12),
            "scrollbar.background": over(0.0),
            "scrollbar.thumb.background": over(0.2),
            "scrollbar.thumb.hover.background": over(0.34),
            "overlay": if dark { "#00000066" } else { "#28263833" },
            "base.red": hues.red.hex(),
            "base.green": hues.green.hex(),
            "base.yellow": hues.yellow.hex(),
            "base.blue": hues.blue.hex(),
            "base.magenta": hues.magenta.hex(),
            "base.cyan": hues.cyan.hex(),
        })
    }

    /// The colors of code.
    fn highlight(&self) -> Value {
        let (light, hues) = (self.light(), self.hues());
        let (text, soft, faint) = (self.text, light.ink.soft, hues.dim);
        let mut colors: Map<String, Value> = [
            ("editor.foreground", text.hex()),
            ("editor.background", light.lit.below.hex()),
            // The light falls on it as on the rest of the pane.
            ("editor.gutter.background", "#00000000".to_owned()),
            ("editor.active_line.background", faded(veil(self.is_dark()), 0.045)),
            ("editor.line_number", hues.number.hex()),
            ("editor.active_line_number", light.ink.soft.hex()),
            ("editor.invisible", faded(hues.number, 0.5)),
            ("conflict", hues.red.hex()),
            ("created", hues.green.hex()),
            ("deleted", hues.red.hex()),
            ("modified", hues.yellow.hex()),
            ("renamed", hues.blue.hex()),
            ("error", hues.red.hex()),
            ("warning", hues.yellow.hex()),
            ("info", hues.blue.hex()),
            ("hint", hues.cyan.hex()),
            ("success", hues.green.hex()),
            ("hidden", faint.hex()),
            ("ignored", faint.hex()),
            ("predictive", faint.hex()),
            ("unreachable", faint.hex()),
        ]
        .map(|(name, color)| (name.to_owned(), json!(color)))
        .into_iter()
        .collect();
        let syntax: Map<String, Value> = [
            (text, &["embedded", "property", "variable"][..]),
            (soft, &["operator", "punctuation", "punctuation.bracket", "punctuation.delimiter", "comment.doc"]),
            (faint, &["comment"]),
            (hues.keyword, &["keyword"]),
            (hues.accent, &["title"]),
            (hues.blue, &["function", "link_text"]),
            (hues.green, &["string", "text.literal"]),
            (hues.yellow, &["attribute", "constructor", "type"]),
            (hues.literal, &["boolean", "constant", "number"]),
            (hues.cyan, &["link_uri", "string.escape", "string.regex", "string.special", "string.special.symbol"]),
            (hues.red, &["tag", "variable.special"]),
        ]
        .iter()
        .flat_map(|(color, names)| names.iter().map(move |name| (*name, color.hex())))
        .map(|(name, color)| {
            let style = match name {
                "comment" | "comment.doc" | "link_uri" => json!({ "color": color, "font_style": "italic" }),
                "title" => json!({ "color": color, "font_weight": 600 }),
                _ => json!({ "color": color }),
            };
            (name.to_owned(), style)
        })
        .collect();
        colors.insert("syntax".into(), syntax.into());
        colors.into()
    }
}

#[cfg(test)]
mod tests {
    use super::palette::{NOTICEABLE, READABLE};
    use super::{Color, Colors, Config, Fall, all};

    #[test]
    fn programs_are_told_the_built_in_theme_until_a_window_opens() {
        let dusk = all(&Config::default()).into_iter().find(|theme| theme.name == "dusk").unwrap();
        assert_eq!(dusk.terminal_colors(), Colors::default());
    }

    #[test]
    fn words_can_be_read_in_every_theme() {
        for theme in all(&Config::default()) {
            let (light, hues) = (theme.light(), theme.hues());
            let check = |what: &str, ink: Color, on: Fall<Color>, least: f32| {
                let contrast = ink.contrast(on.above).min(ink.contrast(on.below));
                assert!(contrast >= least, "{what} in {} is {contrast:.2}:1", theme.name);
            };
            for (what, on) in [("the light", light.lit), ("the island", light.island)] {
                check(&format!("text in {what}"), light.ink.text, on, READABLE);
                check(&format!("what goes with it in {what}"), light.ink.soft, on, READABLE);
                check(&format!("a label in {what}"), light.ink.faint, on, READABLE);
                for lamp in [light.asks, light.works, light.done, light.failed] {
                    check(&format!("a state in {what}"), lamp.ink, on, READABLE);
                }
            }
            for (what, on) in [("the shade", light.shade), ("the ground", light.ground)] {
                check(&format!("text in {what}"), light.cool.text, on, READABLE);
                check(&format!("what goes with it in {what}"), light.cool.soft, on, READABLE);
                check(&format!("a label in {what}"), light.cool.faint, on, READABLE);
            }
            let colors = [hues.red, hues.green, hues.yellow, hues.blue, hues.magenta, hues.cyan, hues.accent, hues.dim];
            colors.into_iter().chain([hues.keyword, hues.literal]).for_each(|hue| {
                check("a color in a terminal", hue, light.lit, READABLE);
            });
            check("a line number", hues.number, light.lit, NOTICEABLE);
        }
    }
}
