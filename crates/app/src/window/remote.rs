//! The card that pairs a phone: a code to point it at, and the way to turn remote control off.

use casterm_proto::Request;
use gpui_kit::component::{ActiveTheme, Sizable, button::*, h_flex};
use gpui_kit::*;
use serde_json::Value;

use super::hub::{ask, fail, request};
use super::workspace::Workspace;
use crate::ui::{backdrop, card};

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
}

impl Workspace {
    /// Turns remote control on, or shows its code again when it is on.
    pub fn show_remote(&mut self, cx: &mut Context<Self>) {
        let answer = ask(Request::RemoteOn { bind: None }, cx);
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                match answer {
                    Ok(answer) => this.pairing = Pairing::of(&answer),
                    Err(error) => fail(error, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn close_remote(&mut self, cx: &mut Context<Self>) {
        self.pairing = None;
        cx.notify();
    }

    pub fn render_remote(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let Pairing { url, code } = self.pairing.clone()?;
        let address = url.split('#').next().unwrap_or_default().to_owned();
        let picture = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let quiet = 3.0;
                let cell = bounds.size.width / (code.len() as f32 + 2.0 * quiet);
                window.paint_quad(fill(bounds, white()).corner_radii(px(10.0)));
                for (row, cells) in code.iter().enumerate() {
                    for (col, _) in cells.bytes().enumerate().filter(|(_, dark)| *dark == b'1') {
                        let at = bounds.origin + point(cell * (col as f32 + quiet), cell * (row as f32 + quiet));
                        window.paint_quad(fill(Bounds::new(at, size(cell + px(0.3), cell + px(0.3))), black()));
                    }
                }
            },
        );
        Some(
            backdrop("remote", cx)
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_remote(cx)))
                .child(
                    card(cx)
                        .w(px(340.0))
                        .p_5()
                        .gap_3()
                        .items_center()
                        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Casterm on your phone"))
                        .child(picture.size(px(240.0)))
                        .child(div().text_xs().text_color(cx.theme().muted_foreground).child(address))
                        .child(div().text_xs().text_center().text_color(cx.theme().muted_foreground).child(
                            "Whoever has this code can type into your terminals. The connection is not encrypted, so use it \
                             over Tailscale or a network you trust.",
                        ))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(Button::new("copy-link").small().label("Copy link").on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                                        this.close_remote(cx);
                                    },
                                )))
                                .child(Button::new("turn-off").small().danger().label("Turn off").on_click(cx.listener(
                                    |this, _, _, cx| {
                                        request(Request::RemoteOff, cx);
                                        this.close_remote(cx);
                                    },
                                ))),
                        ),
                ),
        )
    }
}
