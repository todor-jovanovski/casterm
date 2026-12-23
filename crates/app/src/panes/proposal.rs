//! An edit an agent proposes: the text its file would have, which the user can change before they accept it. The agent
//! waits for their word, and reads the text from the file it is kept in.

use std::path::{Path, PathBuf};
use std::time::Duration;

use casterm_lang::text::Form;
use casterm_proto::{PaneId, Request, paths};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::InputEvent;
use gpui_kit::component::{ActiveTheme, Sizable, button::*, h_flex, v_flex};
use gpui_kit::*;

use super::editor::read;
use super::inline::Inline;
use crate::ui::icon_button;
use crate::window::commands::{AcceptEdit, NextChange, PROPOSAL, PreviousChange, RejectEdit};
use crate::window::config::Config;
use crate::window::hub::{ask_for_text, fail, request};
use crate::window::text_scale::TextScale;
use crate::window::theme::ActiveTones;

pub struct ProposalPane {
    pane: PaneId,
    /// The file the edit is to, as its project has it.
    name: SharedString,
    /// The file that holds the text it would have, and how.
    text: PathBuf,
    form: Form,
    inline: Inline,
    focus: FocusHandle,
    _watch: Task<()>,
    _subscriptions: [Subscription; 3],
}

const DISK_SETTLES: Duration = Duration::from_millis(60);

impl ProposalPane {
    pub fn new(
        pane: PaneId,
        path: PathBuf,
        text: PathBuf,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let before = |path: &Path| read(path).map(|(text, _)| text).unwrap_or_default();
        let (now, form) = read(&text).unwrap_or_else(|why| {
            fail(format!("The edit cannot be shown: {why}"), cx);
            Default::default()
        });
        let inline = Inline::new(&path, before(&path), &now, window, cx);
        inline.show(0, window, cx);
        let (this, watched) = (cx.weak_entity(), path.clone());
        let watch = crate::watch::file(&path, DISK_SETTLES, cx, move |cx| {
            let _ = this.update(cx, |this, cx| {
                this.inline.compare_with(before(&watched), cx);
                cx.notify();
            });
        });
        let focus = cx.focus_handle();
        let subscriptions = [
            cx.subscribe(&inline.editor, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.changed(cx);
                }
            }),
            cx.on_focus(&focus, window, |this, window, cx| {
                this.inline.editor.update(cx, |editor, cx| editor.focus(window, cx));
            }),
            cx.observe_global::<TextScale>(|_, cx| cx.notify()),
        ];
        let name = path.strip_prefix(root).unwrap_or(&path).display().to_string().into();
        Self { pane, name, text, form, inline, focus, _watch: watch, _subscriptions: subscriptions }
    }

    /// Keeps what the user typed where the agent reads it, at once, since it may be accepted at the agent's own side.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.inline.changed(cx);
        cx.notify();
        let text = self.inline.editor.read(cx).text().to_string();
        let written =
            self.form.write(&text).and_then(|text| paths::write(&self.text, text).map_err(|error| error.to_string()));
        if let Err(why) = written {
            fail(format!("What you typed is not kept: {why}"), cx);
        }
    }

    fn accept(&self, cx: &mut Context<Self>) {
        request(Request::Decide { pane: self.pane, accepted: true, reason: String::new() }, cx);
    }

    fn reject(&self, cx: &mut Context<Self>) {
        let pane = self.pane;
        ask_for_text(
            "What the agent should do instead; empty to only reject the edit",
            "",
            cx,
            move |reason, _, cx| {
                request(Request::Decide { pane, accepted: false, reason }, cx);
            },
        );
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (new, gone) = self.inline.counts();
        let theme = cx.theme();
        h_flex()
            .flex_none()
            .h(px(40.0))
            .px_2()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .text_sm()
            .child(div().min_w_0().truncate().child(self.name.clone()))
            .child(div().flex_none().text_color(theme.success).child(format!("+{new}")))
            .child(div().flex_none().text_color(theme.danger).child(format!("−{gone}")))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(cx.tones().ink.faint)
                    .child("Yours to change before you accept it"),
            )
            .child(
                icon_button("previous", IconName::ChevronUp, "Previous change")
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| this.inline.go(false, window, cx))),
            )
            .child(
                icon_button("next", IconName::ChevronDown, "Next change")
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| this.inline.go(true, window, cx))),
            )
            .child(
                Button::new("reject")
                    .small()
                    .label("Reject")
                    .tooltip_with_action("Reject", &RejectEdit, Some(PROPOSAL))
                    .on_click(cx.listener(|this, _, _, cx| this.reject(cx))),
            )
            .child(
                Button::new("accept")
                    .small()
                    .primary()
                    .label("Accept")
                    .tooltip_with_action("Accept", &AcceptEdit, Some(PROPOSAL))
                    .on_click(cx.listener(|this, _, _, cx| this.accept(cx))),
            )
    }
}

impl Focusable for ProposalPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ProposalPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let config = &cx.global::<Config>().window;
        let (font, size) = (config.font.clone(), cx.global::<TextScale>().code(config));
        v_flex()
            .size_full()
            .key_context(PROPOSAL)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &AcceptEdit, _, cx| this.accept(cx)))
            .on_action(cx.listener(|this, _: &RejectEdit, _, cx| this.reject(cx)))
            .on_action(cx.listener(|this, _: &NextChange, window, cx| this.inline.go(true, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousChange, window, cx| this.inline.go(false, window, cx)))
            .child(self.render_bar(cx))
            .child(div().flex_1().min_h_0().child(self.inline.render(font.into(), size)))
    }
}
