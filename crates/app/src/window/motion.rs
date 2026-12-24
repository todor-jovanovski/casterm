//! How things move: they change their shape and place rather than come and go.

use std::time::Duration;

use gpui_kit::base::motion::{Spring, spring};
use gpui_kit::*;

/// The island, when an agent or the pointer moves it, and when a key does.
pub const MORPH: Spring = pixels(400, 0.78);
pub const QUICK: Spring = pixels(210, 0.95);
/// A light that turns into another one.
pub const LAMP: Spring = pixels(500, 1.0);
/// The lamp that is switched on, and its light on its way to the pane.
pub const DAWN: Spring = pixels(900, 1.0);
/// The light, as it follows the user.
pub const SHINE: Spring = pixels(380, 1.0);
/// Stepping back, and in.
pub const STEP: Spring = pixels(440, 0.95);
/// Panes and the sidebars.
pub const SHEET: Spring = pixels(320, 0.9);
/// Tabs that make room for each other.
pub const TAB: Spring = pixels(280, 0.85);

/// How long something takes to be seen that was not there.
pub const APPEARS: Duration = Duration::from_millis(210);
/// How long the light stays on what an agent used of a page, which is long enough to look there.
pub const TOUCH: Duration = Duration::from_millis(1100);

/// A spring for lengths, which is still once nobody sees it move.
const fn pixels(response: u64, damping: f32) -> Spring {
    Spring::new(Duration::from_millis(response)).with_damping(damping).with_epsilon(0.05)
}

/// The same spring for a share between 0 and 1.
pub const fn share(spring: Spring) -> Spring {
    spring.with_epsilon(0.002)
}

/// How much something is so, between not at all and altogether, on its way from one to the other.
pub fn fade(id: impl Into<ElementId>, is_so: bool, policy: Spring, window: &mut Window, cx: &mut App) -> f32 {
    let target = if is_so { 1.0 } else { 0.0 };
    spring(id.into(), target, share(policy), window, cx).clamp(0.0, 1.0)
}

/// How much there is of something that comes up once, as it is first drawn.
pub fn rise(id: &'static str, policy: Spring, window: &mut Window, cx: &mut App) -> f32 {
    let known = window.use_keyed_state((id, 0usize), cx, |_, _| false);
    let is_known = known.update(cx, |known, _| std::mem::replace(known, true));
    if !is_known {
        window.request_animation_frame();
    }
    fade(id, is_known, policy, window, cx)
}

/// Where something is on its way to a place. What was not there before comes from `from`, if that is given.
pub fn glide(
    id: impl Into<ElementId>,
    to: Bounds<Pixels>,
    from: Option<Bounds<Pixels>>,
    policy: Spring,
    window: &mut Window,
    cx: &mut App,
) -> Bounds<Pixels> {
    window.with_id(id, |window| {
        let known = window.use_keyed_state("known", cx, |_, _| false);
        let is_known = known.update(cx, |known, _| std::mem::replace(known, true));
        let goal = from.filter(|_| !is_known).unwrap_or(to);
        if goal != to {
            // A spring starts at the first goal it has, and goes to the next one from there.
            window.request_animation_frame();
        }
        let mut side = |name, length: Pixels| px(spring(name, f32::from(length), policy, window, cx));
        Bounds {
            origin: point(side("x", goal.origin.x), side("y", goal.origin.y)),
            size: size(side("width", goal.size.width).max(px(0.0)), side("height", goal.size.height).max(px(0.0))),
        }
    })
}
