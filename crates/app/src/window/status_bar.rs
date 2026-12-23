//! The line under the panes: the checkout, language servers, and what is running.

use casterm_proto::request::Open;
use casterm_proto::{PaneContent, Request};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex};
use gpui_kit::*;

use super::workspace::Workspace;

impl Workspace {
    pub fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let hub = self.hub.read(cx);
        let session = hub.state.active();
        let branch = session.and_then(|session| session.branch.clone());
        let folder = session.map(|session| casterm_proto::paths::short(&session.root));
        let runs = session.map_or(0, |session| {
            let panes = session.panes();
            let is_run = |id: &casterm_proto::PaneId| {
                hub.state.panes.get(id).is_some_and(|pane| {
                    matches!(pane.content, PaneContent::Terminal { run: Some(_), .. }) && pane.exited.is_none()
                })
            };
            panes.iter().filter(|id| is_run(id)).count()
        });
        let servers: Vec<_> = hub.servers.iter().map(|(name, server)| (name.clone(), server.clone())).collect();
        let debugged = hub.debugger.run.clone().map(|run| (run, hub.debugger.stopped.clone()));
        let connected = hub.connected;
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
            .children(branch.map(|branch| item(IconName::GitBranch, branch)))
            .children(folder.map(|folder| item(IconName::Folder, folder)))
            .child(div().flex_1())
            .children((runs > 0).then(|| item(IconName::Play, format!("{runs} running"))))
            .children(debugged.map(|(run, stopped)| {
                let color = if stopped.is_some() { cx.theme().warning } else { cx.theme().success };
                item(IconName::Bug, format!("{run}: {}", stopped.unwrap_or("running".into()))).text_color(color)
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Where the user sees what it does.
                        let command = vec!["sh".into(), "-c".into(), install.clone()];
                        let open = Open { command, ..Open::default() };
                        this.request(Request::NewTab { session: None, name: None, pane: None, open }, cx);
                        this.hub.update(cx, |hub, _| hub.servers.remove(&name));
                    }))
                    .into_any_element()
            }))
            .children((!connected).then(|| item(IconName::CloudOff, "Connecting to the daemon".into())))
    }
}
