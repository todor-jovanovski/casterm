//! The line under the panes: the checkout, language servers, and what is running.

use casterm_proto::request::Open;
use casterm_proto::{Request, paths};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex};
use gpui_kit::*;

use super::hub::{Hub, request};
use super::workspace::Workspace;

impl Workspace {
    pub fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let hub = Hub::of(cx).read(cx);
        let (state, debugger, connected) = (hub.state.clone(), hub.debugger.clone(), hub.connected);
        let servers: Vec<_> = hub.servers.iter().map(|(name, server)| (name.clone(), server.clone())).collect();
        let (session, pane) = (self.here(&state, cx).map(|(session, _)| session), self.pane(cx));
        let panes = session.map(|session| session.panes()).unwrap_or_default();
        let runs = panes.iter().map(|id| &state.panes[id]);
        let runs = runs.filter(|pane| pane.content.run().is_some() && pane.exited.is_none()).count();
        let item = |icon: IconName, text: String| {
            h_flex().gap_1().child(Icon::new(icon).xsmall()).child(div().truncate().child(text))
        };
        h_flex()
            .flex_none()
            .h(px(26.0))
            .px_3()
            .pb(px(4.0))
            .gap_4()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .children(session.and_then(|it| it.branch.clone()).map(|branch| item(IconName::GitBranch, branch)))
            .children(session.map(|session| item(IconName::Folder, paths::short(&session.root))))
            .child(div().flex_1())
            .children((runs > 0).then(|| item(IconName::Play, format!("{runs} running"))))
            .children(debugger.run.as_ref().map(|run| {
                let color = if debugger.stopped.is_some() { cx.theme().warning } else { cx.theme().success };
                let words = debugger.stopped.as_deref().unwrap_or("running");
                item(IconName::Bug, format!("{run}: {words}")).text_color(color)
            }))
            .children(servers.into_iter().map(|(name, server)| {
                let words = format!("{name}: {}", server.status);
                let id = SharedString::from(format!("server-{name}"));
                let Some(install) = server.install else {
                    return item(IconName::LoaderCircle, words).id(id).max_w(px(360.0)).into_any_element();
                };
                Button::new(id)
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::Download))
                    .label(format!("Install {name}"))
                    .tooltip(install.clone())
                    .tab_stop(false)
                    .on_click(move |_, _, cx| {
                        // Where the user sees what it does.
                        let command = vec!["sh".into(), "-c".into(), install.clone()];
                        request(Request::new_tab(pane, Open { command, ..Open::default() }), cx);
                        Hub::of(cx).update(cx, |hub, cx| {
                            hub.servers.remove(&name);
                            cx.notify();
                        });
                    })
                    .into_any_element()
            }))
            .children((!connected).then(|| item(IconName::CloudOff, "Connecting to the daemon".into())))
    }
}
