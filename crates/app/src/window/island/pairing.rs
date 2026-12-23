//! What pairs a phone: a code to point it at, and the way to turn remote control off.

use casterm_proto::Request;
use gpui_kit::component::h_flex;
use gpui_kit::*;
use serde_json::Value;

use super::faces::{card, headline};
use super::{Island, Opened};
use crate::ui::{Pill, pill};
use crate::window::hub::{ask, fail, request};
use crate::window::theme::ActiveTones;

/// Where Casterm can be reached, as the daemon answers it.
#[derive(Clone)]
pub struct Pairing {
    url: String,
    code: Vec<String>,
}

impl Pairing {
    fn of(answer: &Value) -> Option<Self> {
        let rows = answer["code"].as_array()?.iter().filter_map(|row| row.as_str().map(Into::into));
        Some(Self { url: answer["url"].as_str()?.into(), code: rows.collect() })
    }

    pub fn render(&self, focus: &FocusHandle, cx: &mut Context<Island>) -> impl IntoElement + use<> {
        let Self { url, code } = self.clone();
        let tones = *cx.tones();
        let address = url.split('#').next().unwrap_or_default().to_owned();
        let small = |words: String, color| div().text_size(px(12.0)).text_center().text_color(color).child(words);
        let copy = pill("copy", "Copy link", Pill::Soft).large().on_click(cx.listener(move |this, _, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
            this.close(window, cx);
        }));
        let off = pill("off", "Turn off", Pill::Soft).large().on_click(cx.listener(|this, _, window, cx| {
            request(Request::RemoteOff, cx);
            this.close(window, cx);
        }));
        let warning = "Whoever has this code can type into your terminals. The connection is not encrypted, so use it over \
                       Tailscale or a network you trust.";
        card(px(320.0))
            .items_center()
            .track_focus(focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(headline("Casterm on your phone").mt(px(3.0)).mb(px(12.0)))
            .child(draw(code).size(px(220.0)))
            .child(small(address, tones.ink.text).mt(px(12.0)))
            .child(small(warning.into(), tones.ink.soft).mt(px(6.0)).mb(px(13.0)))
            .child(h_flex().gap(px(7.0)).child(copy).child(off))
    }
}

/// The code, dark on light as cameras expect it.
fn draw(code: Vec<String>) -> Canvas<()> {
    const QUIET: f32 = 3.0;
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let cell = bounds.size.width / (code.len() as f32 + 2.0 * QUIET);
            window.paint_quad(fill(bounds, white()).corner_radii(px(10.0)));
            for (row, cells) in code.iter().enumerate() {
                for (col, _) in cells.bytes().enumerate().filter(|(_, dark)| *dark == b'1') {
                    let at = bounds.origin + point(cell * (col as f32 + QUIET), cell * (row as f32 + QUIET));
                    window.paint_quad(fill(Bounds::new(at, size(cell + px(0.3), cell + px(0.3))), black()));
                }
            }
        },
    )
}

impl Island {
    /// Turns remote control on, or shows its code again when it is on.
    pub fn show_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = ask(Request::RemoteOn { bind: None }, cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| match answer.map(|answer| Pairing::of(&answer)) {
                Ok(Some(pairing)) => this.open(Opened::Pairing(pairing), window, cx),
                Ok(None) => fail("The daemon does not say where it can be reached", cx),
                Err(error) => fail(error, cx),
            });
        })
        .detach();
    }
}
