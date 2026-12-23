//! What a program knows of the terminal it runs in: its size and its colors.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    /// A cell's size in device pixels, which programs that draw images ask for; 0 from a client that does not know it.
    pub cell: (u16, u16),
}

/// The theme's colors, which programs can ask for, as red, green and blue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Colors {
    pub foreground: [u8; 3],
    pub background: [u8; 3],
    pub cursor: [u8; 3],
    /// The 16 ANSI colors.
    pub ansi: [[u8; 3]; 16],
    pub dark: bool,
}

/// What programs are told until a window gives its theme's colors: those of the built-in dark one.
impl Default for Colors {
    fn default() -> Self {
        let rgb = |hex: u32| [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8];
        Self {
            foreground: rgb(0xe8e0da),
            background: rgb(0x3e3642),
            cursor: rgb(0xffd3b2),
            ansi: [
                0x343344, 0xff9398, 0x90e7b6, 0xfcd08b, 0x9bbbf5, 0xe9a7e3, 0xa4dff2, 0xe8e0da, 0xbcaab2, 0xffaaae,
                0xa8ecc6, 0xfcdaa4, 0xb1c9f7, 0xedbae9, 0xb8e6f4, 0xffffff,
            ]
            .map(rgb),
            dark: true,
        }
    }
}
