//! How things move: they change their shape and place rather than come and go, on the springs of docs/design.md.

use std::time::Duration;

use gpui_kit::base::motion::{Spring, spring};
use gpui_kit::*;

/// The light, as it follows the user.
pub const SHINE: Spring = pixels(380, 1.0);
/// Panes and the sidebar.
pub const SHEET: Spring = pixels(320, 0.9);
/// Tabs that make room for each other.
pub const TAB: Spring = pixels(280, 0.85);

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
