//! The window's look, made from a palette: every surface, control, syntax color and terminal color follows from
//! sixteen named colors, so a new theme is sixteen lines.

use std::rc::Rc;

use casterm_proto::Request;
use casterm_proto::terminal::Colors;
use gpui_kit::component::{Theme, ThemeConfig};
use gpui_kit::*;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::config::{Appearance, Config};
use super::hub::request;

#[derive(Clone, Debug, Deserialize)]
pub struct Palette {
    pub name: String,
    mode: Mode,
    /// Behind the panes.
    base: String,
    /// Panes.
    surface: String,
    /// What stands out on a pane: menus, selected rows, cards.
    raised: String,
    border: String,
    text: String,
    muted: String,
    faint: String,
    accent: String,
    red: String,
    green: String,
    yellow: String,
    blue: String,
    magenta: String,
    cyan: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Dark,
    Light,
}

#[derive(Deserialize)]
struct Themes {
    themes: Vec<Palette>,
}

/// Colors the kit's theme has no name for.
#[derive(Clone, Copy)]
pub struct Tones {
    pub base: Hsla,
    pub raised: Hsla,
    pub faint: Hsla,
}

impl Global for Tones {}

struct TerminalColors(Colors);

impl Global for TerminalColors {}

/// The colors programs in terminals can ask for.
pub fn terminal_colors(cx: &App) -> &Colors {
    &cx.global::<TerminalColors>().0
}

pub trait ActiveTones {
    fn tones(&self) -> Tones;
}

impl ActiveTones for App {
    fn tones(&self) -> Tones {
        *self.global::<Tones>()
    }
}

/// The themes there are, the user's before the built-in ones they replace.
pub fn all(config: &Config) -> Vec<Palette> {
    let mut themes = config.themes.clone();
    let built_in = toml::from_str::<Themes>(include_str!("themes.toml")).map(|file| file.themes).unwrap_or_default();
    for theme in built_in {
        if !themes.iter().any(|own| own.name == theme.name) {
            themes.push(theme);
        }
    }
    themes
}

pub fn is_light(config: &Config, name: &str) -> bool {
    all(config).iter().any(|theme| theme.name == name && theme.mode == Mode::Light)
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
    let fallback = if dark { "foundry" } else { "plaster" };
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

impl Palette {
    fn apply(&self, config: &Config, cx: &mut App) {
        let color = |hex: &str| Hsla::from(parse(hex));
        cx.set_global(Tones { base: color(&self.base), raised: color(&self.raised), faint: color(&self.faint) });
        let theme: ThemeConfig = match serde_json::from_value(self.kit_theme(config)) {
            Ok(theme) => theme,
            Err(error) => return eprintln!("the theme {} is broken: {error}", self.name),
        };
        Theme::update(cx, |current| current.apply_config(&Rc::new(theme)));
    }

    fn terminal_colors(&self) -> Colors {
        let dark = self.mode == Mode::Dark;
        let rgb = |hex: &str| {
            let color = parse(hex);
            [color.r, color.g, color.b].map(|channel| (channel * 255.0).round() as u8)
        };
        // The bright colors stand out a little more from the background.
        let bright = |hex: &str| {
            let (end, share) = if dark { (255.0, 0.22) } else { (0.0, 0.18) };
            rgb(hex).map(|channel| (f32::from(channel) + (end - f32::from(channel)) * share) as u8)
        };
        let (black, white) = if dark { (&self.raised, &self.text) } else { (&self.text, &self.faint) };
        let mut ansi = [[0; 3]; 16];
        (ansi[0], ansi[7], ansi[8]) = (rgb(black), rgb(white), rgb(&self.faint));
        ansi[15] = if dark { [255; 3] } else { rgb(&self.muted) };
        let hues = [&self.red, &self.green, &self.yellow, &self.blue, &self.magenta, &self.cyan];
        for (index, hue) in hues.into_iter().enumerate() {
            (ansi[index + 1], ansi[index + 9]) = (rgb(hue), bright(hue));
        }
        let (foreground, background, cursor) = (rgb(&self.text), rgb(&self.surface), rgb(&self.accent));
        Colors { foreground, background, cursor, ansi, dark }
    }

    fn kit_theme(&self, config: &Config) -> Value {
        json!({
            "name": self.name,
            "mode": if self.mode == Mode::Dark { "dark" } else { "light" },
            "font.size": config.window.interface_size,
            "mono_font.family": config.window.font,
            "mono_font.size": config.window.font_size,
            "radius": 7,
            "radius.lg": 11,
            "colors": self.kit_colors(),
            "highlight": self.highlight(),
        })
    }

    /// The colors of the kit's surfaces and controls that do not follow from others by its own rules.
    fn kit_colors(&self) -> Value {
        let Self { base, surface, raised, border, text, muted, faint, accent, .. } = self;
        let Self { red, green, yellow, blue, magenta, cyan, .. } = self;
        let dark = self.mode == Mode::Dark;
        json!({
            "background": surface,
            "foreground": text,
            "border": border,
            "muted.background": raised,
            "muted.foreground": muted,
            "primary.background": accent,
            "primary.foreground": if dark { base } else { surface },
            "secondary.background": raised,
            "secondary.hover.background": border,
            "popover.background": raised,
            "info.background": blue,
            "link": blue,
            "ring": fade(accent, "99"),
            "list.active.background": fade(accent, "26"),
            "scrollbar.background": fade(surface, "00"),
            "scrollbar.thumb.background": fade(faint, "66"),
            "scrollbar.thumb.hover.background": fade(faint, "aa"),
            "overlay": if dark { "#00000066" } else { "#2b262233" },
            "base.red": red,
            "base.green": green,
            "base.yellow": yellow,
            "base.blue": blue,
            "base.magenta": magenta,
            "base.cyan": cyan,
        })
    }

    /// The colors of code.
    fn highlight(&self) -> Value {
        let Self { surface, raised, text, muted, faint, accent, red, green, yellow, blue, magenta, cyan, .. } = self;
        let (active_line, invisible) = (fade(raised, "70"), fade(faint, "80"));
        let mut colors: Map<String, Value> = [
            ("editor.foreground", text),
            ("editor.background", surface),
            ("editor.active_line.background", &active_line),
            ("editor.line_number", faint),
            ("editor.active_line_number", text),
            ("editor.invisible", &invisible),
            ("conflict", red),
            ("created", green),
            ("deleted", red),
            ("modified", yellow),
            ("renamed", blue),
            ("error", red),
            ("warning", yellow),
            ("info", blue),
            ("hint", cyan),
            ("success", green),
            ("hidden", faint),
            ("ignored", faint),
            ("predictive", faint),
            ("unreachable", faint),
        ]
        .map(|(name, color)| (name.to_owned(), json!(color)))
        .into_iter()
        .collect();
        let syntax: Map<String, Value> = [
            (text, &["embedded", "property", "variable"][..]),
            (muted, &["operator", "punctuation", "punctuation.bracket", "punctuation.delimiter", "comment.doc"]),
            (faint, &["comment"]),
            (accent, &["keyword", "title"]),
            (blue, &["function", "link_text"]),
            (green, &["string", "text.literal"]),
            (yellow, &["attribute", "constructor", "type"]),
            (magenta, &["boolean", "constant", "number"]),
            (cyan, &["link_uri", "string.escape", "string.regex", "string.special", "string.special.symbol"]),
            (red, &["tag", "variable.special"]),
        ]
        .iter()
        .flat_map(|(color, names)| names.iter().map(move |name| (*name, *color)))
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

fn fade(hex: &str, alpha: &str) -> String {
    format!("{hex}{alpha}")
}

fn parse(hex: &str) -> Rgba {
    Rgba::try_from(hex).unwrap_or_else(|_| rgb(0xff00ff))
}

#[cfg(test)]
mod tests {
    use super::{Colors, Config, all};

    #[test]
    fn programs_are_told_the_built_in_theme_until_a_window_opens() {
        let foundry = all(&Config::default()).into_iter().find(|theme| theme.name == "foundry").unwrap();
        assert_eq!(foundry.terminal_colors(), Colors::default());
    }
}
