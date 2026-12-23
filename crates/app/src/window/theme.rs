//! The window's look, made from a palette: every surface, control, syntax color and terminal color follows from
//! sixteen named colors, so a new theme is sixteen lines.

use std::collections::HashMap;
use std::rc::Rc;

use casterm_proto::Request;
use gpui_kit::component::{ActiveTheme, Theme, ThemeConfig};
use gpui_kit::*;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::config::{Appearance, Config};
use super::hub::Hub;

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
    pub surface: Hsla,
    pub raised: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
}

impl Global for Tones {}

struct TerminalColors(Vec<[u8; 3]>);

impl Global for TerminalColors {}

/// The colors programs in terminals can ask for: foreground, background, cursor, and the 16 ANSI ones.
pub fn terminal_colors(cx: &App) -> Vec<[u8; 3]> {
    cx.global::<TerminalColors>().0.clone()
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
pub fn apply(config: &Config, window: Option<&Window>, hub: &Entity<Hub>, cx: &mut App) {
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
    let dark = palette.mode == Mode::Dark;
    hub.update(cx, |hub, cx| hub.request(Request::Colors { colors, dark }, cx));
}

impl Palette {
    fn apply(&self, config: &Config, cx: &mut App) {
        let color = |hex: &str| Hsla::from(parse(hex));
        cx.set_global(Tones {
            base: color(&self.base),
            surface: color(&self.surface),
            raised: color(&self.raised),
            faint: color(&self.faint),
            accent: color(&self.accent),
        });
        let theme: ThemeConfig = match serde_json::from_value(self.kit_theme(config)) {
            Ok(theme) => theme,
            Err(error) => return eprintln!("the theme {} is broken: {error}", self.name),
        };
        Theme::update(cx, |current| current.apply_config(&Rc::new(theme)));
    }

    fn terminal_colors(&self) -> Vec<[u8; 3]> {
        let bytes = |hex: &str| {
            let color = parse(hex);
            [color.r, color.g, color.b].map(|channel| (channel * 255.0).round() as u8)
        };
        let dark = self.mode == Mode::Dark;
        let toward = |hex: &str| {
            let (end, share) = if dark { (255.0, 0.22) } else { (0.0, 0.18) };
            bytes(hex).map(|channel| (f32::from(channel) + (end - f32::from(channel)) * share) as u8)
        };
        let plain = [&self.red, &self.green, &self.yellow, &self.blue, &self.magenta, &self.cyan];
        let (black, white) = if dark { (&self.raised, &self.text) } else { (&self.text, &self.faint) };
        let mut colors = vec![bytes(&self.text), bytes(&self.surface), bytes(&self.accent), bytes(black)];
        colors.extend(plain.iter().map(|hex| bytes(hex)));
        colors.push(bytes(white));
        colors.push(bytes(&self.faint));
        colors.extend(plain.iter().map(|hex| toward(hex)));
        colors.push(if dark { [255; 3] } else { bytes(&self.muted) });
        colors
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

    /// The colors of the kit's surfaces and controls, by the kit's names for them.
    fn kit_colors(&self) -> HashMap<&'static str, String> {
        let Self { base, surface, raised, border, text, muted, faint, accent, .. } = self;
        let Self { red, green, yellow, blue, magenta, cyan, .. } = self;
        let dark = self.mode == Mode::Dark;
        let on_accent = if dark { base } else { surface };
        let (selection_alpha, overlay) = if dark { ("40", "#00000066") } else { ("33", "#2b262233") };
        HashMap::from([
            ("background", surface.clone()),
            ("foreground", text.clone()),
            ("border", border.clone()),
            ("accent.background", raised.clone()),
            ("accent.foreground", text.clone()),
            ("muted.background", raised.clone()),
            ("muted.foreground", muted.clone()),
            ("primary.background", accent.clone()),
            ("primary.foreground", on_accent.clone()),
            ("primary.hover.background", fade(accent, "e6")),
            ("primary.active.background", fade(accent, "cc")),
            ("secondary.background", raised.clone()),
            ("secondary.foreground", text.clone()),
            ("secondary.hover.background", border.clone()),
            ("secondary.active.background", border.clone()),
            ("popover.background", raised.clone()),
            ("popover.foreground", text.clone()),
            ("input.border", border.clone()),
            ("ring", fade(accent, "99")),
            ("caret", accent.clone()),
            ("selection.background", fade(accent, selection_alpha)),
            ("link", blue.clone()),
            ("link.hover", blue.clone()),
            ("link.active", blue.clone()),
            ("list.background", surface.clone()),
            ("list.hover.background", fade(raised, "b0")),
            ("list.active.background", fade(accent, "26")),
            ("list.active.border", fade(accent, "80")),
            ("list.even.background", surface.clone()),
            ("list.head.background", surface.clone()),
            ("sidebar.background", base.clone()),
            ("sidebar.foreground", text.clone()),
            ("sidebar.border", base.clone()),
            ("sidebar.accent.background", raised.clone()),
            ("sidebar.accent.foreground", text.clone()),
            ("sidebar.primary.background", accent.clone()),
            ("sidebar.primary.foreground", on_accent.clone()),
            ("title_bar.background", base.clone()),
            ("title_bar.border", base.clone()),
            ("status_bar.background", base.clone()),
            ("status_bar.border", base.clone()),
            ("tab_bar.background", base.clone()),
            ("tab.background", base.clone()),
            ("tab.foreground", muted.clone()),
            ("tab.active.background", surface.clone()),
            ("tab.active.foreground", text.clone()),
            ("table.background", surface.clone()),
            ("table.head.background", surface.clone()),
            ("table.head.foreground", muted.clone()),
            ("table.even.background", surface.clone()),
            ("table.row.border", border.clone()),
            ("table.hover.background", fade(raised, "80")),
            ("table.active.background", fade(accent, "26")),
            ("scrollbar.background", fade(surface, "00")),
            ("scrollbar.thumb.background", fade(faint, "66")),
            ("scrollbar.thumb.hover.background", fade(faint, "aa")),
            ("drag.border", accent.clone()),
            ("drop_target.background", fade(accent, "22")),
            ("danger.background", red.clone()),
            ("danger.foreground", on_accent.clone()),
            ("success.background", green.clone()),
            ("success.foreground", on_accent.clone()),
            ("warning.background", yellow.clone()),
            ("warning.foreground", on_accent.clone()),
            ("info.background", blue.clone()),
            ("info.foreground", on_accent.clone()),
            ("window.border", border.clone()),
            ("overlay", overlay.to_owned()),
            ("skeleton.background", raised.clone()),
            ("progress.bar.background", accent.clone()),
            ("base.red", red.clone()),
            ("base.green", green.clone()),
            ("base.yellow", yellow.clone()),
            ("base.blue", blue.clone()),
            ("base.magenta", magenta.clone()),
            ("base.cyan", cyan.clone()),
        ])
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

/// The color of an agent's state, the same wherever it shows.
pub fn state_color(state: casterm_proto::AgentState, cx: &App) -> Hsla {
    use casterm_proto::AgentState;
    match state {
        AgentState::Blocked => cx.theme().warning,
        AgentState::Failed => cx.theme().danger,
        AgentState::Done => cx.theme().success,
        AgentState::Working => cx.theme().info,
        AgentState::Idle => cx.tones().faint,
    }
}
