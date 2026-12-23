//! Colors as the eye tells them apart (OKLab), in which they are mixed, and how well one can be read on another.

use gpui_kit::{Hsla, Rgba};
use serde::Deserialize;

/// A color by its lightness, from 0 to 1, and by how far it is from gray towards red and towards yellow.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(try_from = "String")]
pub struct Color {
    pub lightness: f32,
    red: f32,
    yellow: f32,
}

impl Color {
    pub const BLACK: Self = Self { lightness: 0.0, red: 0.0, yellow: 0.0 };

    /// This color with some of another one in it.
    pub fn mixed(self, other: Self, share: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * share;
        Self {
            lightness: mix(self.lightness, other.lightness),
            red: mix(self.red, other.red),
            yellow: mix(self.yellow, other.yellow),
        }
    }

    /// Mixed in color, but not in lightness, which is changed by itself.
    pub fn tinted(self, other: Self, share: f32, lightness: f32) -> Self {
        Self { lightness: self.lightness + lightness, ..self.mixed(other, share) }
    }

    /// The same hue at another lightness, with a share of its colorfulness.
    pub fn at(self, lightness: f32, colorfulness: f32) -> Self {
        Self { lightness, red: self.red * colorfulness, yellow: self.yellow * colorfulness }
    }

    /// How much this and another color differ in brightness, from 1 to 21, as WCAG has it.
    pub fn contrast(self, other: Self) -> f32 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// This color, moved away from the brightness of what it lies on until it can be read there.
    pub fn legible_on(self, ground: Self, least: f32) -> Self {
        const STEP: f32 = 0.008;
        let step = if ground.luminance() < 0.18 { STEP } else { -STEP };
        let mut color = self;
        while color.contrast(ground) < least && (0.0..1.0).contains(&color.lightness) {
            color.lightness += step;
        }
        color
    }

    pub fn hex(self) -> String {
        self.rgb().iter().fold("#".to_owned(), |hex, channel| format!("{hex}{channel:02x}"))
    }

    pub fn rgb(self) -> [u8; 3] {
        self.linear().map(|channel| {
            let bright = if channel <= 0.003_130_8 { 12.92 * channel } else { 1.055 * channel.powf(1.0 / 2.4) - 0.055 };
            (bright * 255.0).round() as u8
        })
    }

    fn luminance(self) -> f32 {
        // As it is shown, so with what rounding to eight bits does to it.
        let [r, g, b] = self.rgb().map(|channel| linear(f32::from(channel) / 255.0));
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn linear(self) -> [f32; 3] {
        let Self { lightness, red: a, yellow: b } = self;
        let l = (lightness + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
        let m = (lightness - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
        let s = (lightness - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
        [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
            -0.004_196_086 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ]
        .map(|channel| channel.clamp(0.0, 1.0))
    }
}

fn linear(channel: f32) -> f32 {
    if channel <= 0.040_45 { channel / 12.92 } else { ((channel + 0.055) / 1.055).powf(2.4) }
}

impl From<Rgba> for Color {
    fn from(color: Rgba) -> Self {
        let [r, g, b] = [color.r, color.g, color.b].map(linear);
        let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        Self {
            lightness: 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            red: 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            yellow: 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        }
    }
}

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(hex: String) -> Result<Self, String> {
        Rgba::try_from(hex.as_str()).map(Into::into).map_err(|_| format!("{hex} is no color, as #1d2132 is one"))
    }
}

impl From<Color> for Hsla {
    fn from(color: Color) -> Self {
        let [r, g, b] = color.rgb().map(|channel| f32::from(channel) / 255.0);
        Rgba { r, g, b, a: 1.0 }.into()
    }
}
