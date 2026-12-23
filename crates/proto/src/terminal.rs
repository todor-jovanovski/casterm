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
            foreground: rgb(0xece6de),
            background: rgb(0x1a1715),
            cursor: rgb(0xff8a3d),
            ansi: [
                0x24201d, 0xf2685c, 0xa3c46c, 0xf2b85f, 0x82aee6, 0xcc98dc, 0x74c7b5, 0xece6de, 0x665d54, 0xf4897f,
                0xb7d08c, 0xf4c782, 0x9dbfeb, 0xd7aee3, 0x92d3c5, 0xffffff,
            ]
            .map(rgb),
            dark: true,
        }
    }
}
