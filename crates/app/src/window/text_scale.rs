//! How much bigger or smaller than configured the user wants text for now.

use gpui_kit::{App, BorrowAppContext, Global, Pixels, px};

use super::config::Window;

#[derive(Clone, Copy, Default)]
pub struct TextScale(i32);

impl Global for TextScale {}

impl TextScale {
    /// The size of terminals' and code's text.
    pub fn code(self, config: &Window) -> Pixels {
        px((config.font_size + self.0 as f32).clamp(6.0, 60.0))
    }

    pub fn change(by: i32, cx: &mut App) {
        cx.update_global::<Self, _>(|scale, _| scale.0 = (scale.0 + by).clamp(-20, 40));
    }

    pub fn reset(cx: &mut App) {
        cx.set_global(Self::default());
    }
}
