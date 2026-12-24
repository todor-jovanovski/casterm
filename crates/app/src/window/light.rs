//! What shines, and what is in its way. A light is a shadow with a color, and it is felt more than seen: how strong each
//! one is was tried by eye, for a dark window and for a bright one, on which white light hardly shows.

use casterm_proto::AgentState;
use gpui_kit::*;

use super::agents;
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

/// The states whose light burns in the island, each with how much of it does.
pub struct Shines(pub Vec<(AgentState, f32)>);

impl Shines {
    fn of(&self, wanted: AgentState) -> f32 {
        self.0.iter().find(|(state, _)| *state == wanted).map_or(0.0, |(_, share)| *share)
    }

    /// How much is left for the lamp's own light.
    fn calm(&self) -> f32 {
        1.0 - self.0.iter().fold(0.0, |most: f32, (_, share)| most.max(*share))
    }
}

/// What falls from the island on the panes: the light of the lamp, or that of who asks, is done or failed. It is an
/// ellipse above the window whose shadow is thrown into it, and `spread` widens it for what the user opened.
pub fn from_island(center: f32, spread: f32, shines: &Shines, cx: &App) -> Div {
    let tones = cx.tones();
    let thrown = |color: Hsla, share: f32| {
        BoxShadow::new(px(0.0), px(56.0), color.opacity(share)).blur_radius(px(43.0)).spread_radius(px(24.0))
    };
    let strength = |state| match (tones.dark, state) {
        (true, AgentState::Blocked) => 0.24,
        (true, AgentState::Failed) | (false, AgentState::Failed) => 0.22,
        (true, _) => 0.18,
        (false, _) => 0.4,
    };
    // On a bright ground a light has to be brighter than the ground to be one, but it falls on dark words too, which are
    // to stay dark.
    let bright = |color: Hsla| if tones.dark { color } else { color.blend(white().opacity(0.45)) };
    let mut lights = vec![thrown(tones.shine, shines.calm() * if tones.dark { 0.11 } else { 0.38 })];
    lights.extend(
        shines.0.iter().filter(|(_, share)| *share > 0.0).filter_map(|(state, share)| {
            Some(thrown(bright(agents::lamp(*state, cx)?.light), strength(*state) * share))
        }),
    );
    let width = 420.0 + 340.0 * spread;
    placed(Bounds::new(point(px(center - width / 2.0), px(-96.0)), size(px(width), px(90.0))))
        .rounded_full()
        .shadow(lights)
}

/// What is around the island: its edge, which burns while an agent asks, and what it hides of its own light.
pub fn around_island(shines: &Shines, is_card: bool, cx: &App) -> Vec<BoxShadow> {
    let tones = cx.tones();
    let asks = shines.of(AgentState::Blocked);
    let edge = if tones.dark { tones.shine.opacity(0.16) } else { tones.line };
    let below = |y: f32, blur: f32, spread: f32| {
        BoxShadow::new(px(0.0), px(y), tones.shadow).blur_radius(px(blur)).spread_radius(px(spread))
    };
    let mut around =
        if is_card { vec![below(14.0, 15.0, -6.0), below(40.0, 45.0, -10.0)] } else { vec![below(8.0, 13.0, 0.0)] };
    around.push(glow(edge.opacity(1.0 - asks), 0.0, 1.0));
    if asks > 0.0 {
        around.push(glow(tones.asks.light.opacity(0.35 * asks), 0.0, 1.0));
        around.push(glow(tones.asks.light.opacity(0.24 * asks), 18.0, 1.0));
    }
    around.push(BoxShadow::new(px(0.0), px(-1.0), tones.shine.opacity(0.24)).inset());
    around
}

/// Around a sheet in the sidebar, as far as it lies in the light, which is a shadow on a bright ground, and amber where an
/// agent on it asks. There is little room for it, so it is narrower than around panes.
pub fn around_small(strength: f32, asks: bool, cx: &App) -> Vec<BoxShadow> {
    let tones = cx.tones();
    let mut around = if tones.dark {
        vec![glow(tones.shine.opacity(0.13 * strength), 7.0, 1.0)]
    } else {
        vec![BoxShadow::new(px(0.0), px(2.0), tones.shadow.opacity(strength)).blur_radius(px(5.0))]
    };
    around.extend(asks.then(|| glow(tones.asks.light.opacity(0.28), 6.0, 0.0)));
    around
}

/// What an agent has just used of a page, with the light of one that works around it. A shadow would lie over it too.
pub fn touched(at: Bounds<Pixels>, strength: f32, cx: &App) -> Div {
    let color = agents::lamp(AgentState::Working, cx).map_or(cx.tones().shine, |lamp| lamp.light);
    let ring = |width: f32, out: f32, share: f32| {
        let line = placed(at.dilate(px(out))).rounded(px(4.0 + out)).border(px(width));
        line.border_color(color.opacity(share * strength))
    };
    div().absolute().inset_0().child(ring(5.0, 7.0, 0.3)).child(ring(2.0, 2.0, 0.95))
}

/// The place where what is dragged would land.
pub fn landing(at: Bounds<Pixels>, corner: Pixels, cx: &App) -> Div {
    let color = cx.tones().shine;
    placed(at).rounded(corner).bg(color.opacity(0.16)).shadow(vec![glow(color.opacity(0.22), 25.0, 6.0)])
}

/// Something at a place of its own.
pub fn placed(at: Bounds<Pixels>) -> Div {
    div().absolute().left(at.origin.x).top(at.origin.y).w(at.size.width).h(at.size.height)
}
