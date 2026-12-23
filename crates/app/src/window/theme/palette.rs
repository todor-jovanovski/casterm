//! A theme as it is written down, and everything that follows from it: light and shade, and words that can be read in
//! both.

use gpui_kit::{Background, Hsla, linear_color_stop, linear_gradient, rgb};
use serde::Deserialize;

use super::color::Color;

/// Fourteen colors are enough for a theme. One that wants a say in how light falls names that too.
#[derive(Clone, Debug, Deserialize)]
pub struct Palette {
    pub name: String,
    pub mode: Mode,
    /// Behind the panes.
    pub base: Color,
    /// Panes.
    pub surface: Color,
    /// What stands out on a pane: menus, cards.
    pub raised: Color,
    pub border: Color,
    pub text: Color,
    pub muted: Color,
    pub faint: Color,
    pub accent: Color,
    pub red: Color,
    pub green: Color,
    pub yellow: Color,
    pub blue: Color,
    pub magenta: Color,
    pub cyan: Color,
    /// Keywords in code, which have the accent otherwise.
    keyword: Option<Color>,
    /// Numbers in code, which are magenta otherwise.
    number: Option<Color>,
    light: Option<Light>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Dark,
    Light,
}

/// A surface from above to below, as light that comes from above falls on it.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(from = "[C; 2]", bound = "C: Deserialize<'de>")]
pub struct Fall<C> {
    pub above: C,
    pub below: C,
}

/// Words on a surface: what is read, what goes with it, and labels.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(from = "[C; 3]", bound = "C: Deserialize<'de>")]
pub struct Inks<C> {
    pub text: C,
    pub soft: C,
    pub faint: C,
}

/// The light an agent's state burns in, and that color as words have it.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(from = "[C; 2]", bound = "C: Deserialize<'de>")]
pub struct Lamp<C> {
    pub light: C,
    pub ink: C,
}

/// How light and shade look.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Light {
    /// Behind the panes.
    pub ground: Fall<Color>,
    /// The panes the user is not in, and the one they are in.
    pub shade: Fall<Color>,
    pub lit: Fall<Color>,
    pub island: Fall<Color>,
    /// Words in the light and on the island.
    pub ink: Inks<Color>,
    /// Words in the shade and on the ground.
    pub cool: Inks<Color>,
    pub asks: Lamp<Color>,
    pub works: Lamp<Color>,
    pub done: Lamp<Color>,
    pub failed: Lamp<Color>,
}

/// The colors of terminals and code, which can be read where the light is.
pub struct Hues {
    pub red: Color,
    pub green: Color,
    pub yellow: Color,
    pub blue: Color,
    pub magenta: Color,
    pub cyan: Color,
    pub accent: Color,
    pub dim: Color,
    /// Line numbers.
    pub number: Color,
    pub keyword: Color,
    pub literal: Color,
}

/// How much words differ from what they lie on, and how much line numbers do.
pub const READABLE: f32 = 4.5;
pub const NOTICEABLE: f32 = 3.0;

impl Palette {
    pub fn is_dark(&self) -> bool {
        self.mode == Mode::Dark
    }

    /// How light and shade look: as the theme says, or as they follow from its colors.
    pub fn light(&self) -> Light {
        self.light.unwrap_or_else(|| if self.is_dark() { self.at_night() } else { self.by_day() })
    }

    fn at_night(&self) -> Light {
        let lamp = lamp();
        let ground = self.base.mixed(Color::BLACK, 0.06);
        self.with_words(
            Fall { above: ground, below: ground.mixed(lamp, 0.045) },
            Fall { above: self.surface, below: self.surface.mixed(self.base, 0.3) },
            Fall { above: self.surface.tinted(lamp, 0.2, 0.115), below: self.surface.tinted(lamp, 0.07, 0.055) },
            Fall { above: self.raised.tinted(lamp, 0.06, 0.03), below: self.raised },
        )
    }

    fn by_day(&self) -> Light {
        let lamp = lamp();
        let ground = self.border.mixed(self.base, 0.15);
        let shade = self.base.mixed(self.border, 0.45);
        self.with_words(
            Fall { above: ground, below: ground.mixed(lamp, 0.25) },
            Fall { above: shade, below: shade.mixed(self.base, 0.3) },
            Fall { above: self.surface, below: self.surface.mixed(lamp, 0.06) },
            Fall { above: self.surface, below: self.surface.mixed(lamp, 0.05) },
        )
    }

    fn with_words(&self, ground: Fall<Color>, shade: Fall<Color>, lit: Fall<Color>, island: Fall<Color>) -> Light {
        let in_light = |color: Color, least| color.legible_on(lit.above, least).legible_on(lit.below, least);
        // The ground and the shade have the same words.
        let in_shade = |color: Color, least| {
            [ground.above, ground.below, shade.above, shade.below]
                .iter()
                .fold(color, |it, on| it.legible_on(*on, least))
        };
        let lamp = |light: Color| Lamp { light, ink: in_light(light, READABLE) };
        Light {
            ground,
            shade,
            lit,
            island,
            ink: Inks {
                text: in_light(self.text, 7.0),
                soft: in_light(self.text.mixed(self.muted, 0.45), 6.0),
                faint: in_light(self.muted, READABLE),
            },
            cool: Inks {
                text: in_shade(self.text.mixed(self.muted, 0.4), 7.0),
                soft: in_shade(self.muted, 5.0),
                faint: in_shade(self.muted.mixed(self.faint, 0.35), READABLE),
            },
            asks: lamp(self.yellow),
            works: lamp(self.blue),
            done: lamp(self.green),
            failed: lamp(self.red),
        }
    }

    pub fn hues(&self) -> Hues {
        let lit = self.light().lit;
        let in_light = |color: Color, least| color.legible_on(lit.above, least).legible_on(lit.below, least);
        let hue = |color| in_light(color, READABLE);
        Hues {
            red: hue(self.red),
            green: hue(self.green),
            yellow: hue(self.yellow),
            blue: hue(self.blue),
            magenta: hue(self.magenta),
            cyan: hue(self.cyan),
            accent: hue(self.accent),
            dim: hue(self.muted),
            number: in_light(self.faint, NOTICEABLE),
            keyword: hue(self.keyword.unwrap_or(self.accent)),
            literal: hue(self.number.unwrap_or(self.magenta)),
        }
    }
}

/// The color of the light a user's pane lies in.
fn lamp() -> Color {
    rgb(0xffd0b0).into()
}

impl<C> Fall<C> {
    pub fn map<D>(self, to: impl Fn(C) -> D) -> Fall<D> {
        Fall { above: to(self.above), below: to(self.below) }
    }
}

impl Fall<Hsla> {
    /// The surface as something to paint.
    pub fn paint(self) -> Background {
        linear_gradient(180.0, linear_color_stop(self.above, 0.0), linear_color_stop(self.below, 1.0))
    }
}

impl<C> Inks<C> {
    pub fn map<D>(self, to: impl Fn(C) -> D) -> Inks<D> {
        Inks { text: to(self.text), soft: to(self.soft), faint: to(self.faint) }
    }
}

impl<C> Lamp<C> {
    pub fn map<D>(self, to: impl Fn(C) -> D) -> Lamp<D> {
        Lamp { light: to(self.light), ink: to(self.ink) }
    }
}

impl<C> From<[C; 2]> for Fall<C> {
    fn from([above, below]: [C; 2]) -> Self {
        Self { above, below }
    }
}

impl<C> From<[C; 3]> for Inks<C> {
    fn from([text, soft, faint]: [C; 3]) -> Self {
        Self { text, soft, faint }
    }
}

impl<C> From<[C; 2]> for Lamp<C> {
    fn from([light, ink]: [C; 2]) -> Self {
        Self { light, ink }
    }
}
