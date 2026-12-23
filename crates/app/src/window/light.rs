//! What shines, and what is in its way. A light is a shadow with a color, and it is felt more than seen: how strong each
//! one is was tried by eye, for a dark window and for a bright one, on which white light hardly shows.

use gpui_kit::*;

use super::theme::ActiveTones;

/// How much of a pane in the shade shows, whose colors need more on a bright ground.
pub fn in_shade(cx: &App) -> f32 {
    if cx.tones().dark { 0.78 } else { 0.93 }
}

/// A light all around something, in that thing's shape. GPUI's blur is a standard deviation, half of what CSS calls blur.
pub fn glow(color: Hsla, blur: f32, spread: f32) -> BoxShadow {
    BoxShadow::new(px(0.0), px(0.0), color).blur_radius(px(blur)).spread_radius(px(spread))
}

/// A line of light where something begins, or all around in it.
pub fn edge(color: Hsla) -> BoxShadow {
    glow(color, 0.0, 1.0).inset()
}

/// The upper edge of a surface, on which light falls first.
pub fn brink(share: f32) -> BoxShadow {
    BoxShadow::new(px(0.0), px(1.0), white().opacity(share)).inset()
}

/// The light the user's pane lies in, which goes with them from one to the next.
pub fn pool(at: Bounds<Pixels>, strength: f32, cx: &App) -> Div {
    let tones = cx.tones();
    let light = if tones.dark {
        glow(tones.shine.opacity(0.14), 40.0, 14.0)
    } else {
        glow(tones.shine.opacity(0.5), 35.0, 26.0)
    };
    placed(at).rounded(px(40.0)).opacity(strength).shadow(vec![light])
}

/// What the user's pane hides of the light. It is nearest to the lamp, so that falls to the side that is away from it:
/// `aside` is how far the pane is from the middle, as a share of the window.
pub fn shadow_of_lit(aside: f32, strength: f32, cx: &App) -> Vec<BoxShadow> {
    let shade = cx.tones().shadow.opacity(strength);
    vec![
        BoxShadow::new(px(aside * 14.0), px(2.0), shade).blur_radius(px(2.5)),
        BoxShadow::new(px(aside * 90.0), px(20.0), shade).blur_radius(px(22.0)).spread_radius(px(-14.0)),
    ]
}

/// The light behind a pane that asks, which is seen from the corner of the eye.
pub fn behind_asking(cx: &App) -> BoxShadow {
    glow(cx.tones().asks.light.opacity(0.31), 20.0, 3.0)
}

/// Something at a place of its own.
pub fn placed(at: Bounds<Pixels>) -> Div {
    div().absolute().left(at.origin.x).top(at.origin.y).w(at.size.width).h(at.size.height)
}
