//! The diff that shows, whose hunks and lines can be staged on their own, and whose conflicts can be settled.

use casterm_git::{Repo, parse_diff};
use gpui_kit::assets::IconName;
use gpui_kit::component::diff::{Diff, DiffEvent, DiffFile, DiffState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Sizable, button::*, h_flex};
use gpui_kit::*;

use super::GitPane;
use crate::panes::patch::{count, covered, these_lines};
use crate::ui::icon_button;
use crate::window::hub::fail;

/// What becomes of changed lines.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Act {
    Stage,
    Unstage,
    Discard,
}

impl Act {
    fn name(self) -> &'static str {
        match self {
            Self::Stage => "Stage",
            Self::Unstage => "Unstage",
            Self::Discard => "Discard",
        }
    }
}

impl GitPane {
    /// Reads a diff beside the window, and shows it.
    pub fn show_diff(
        &mut self,
        cx: &mut Context<Self>,
        read: impl FnOnce(&Repo) -> anyhow::Result<String> + Send + 'static,
    ) {
        self.show_files(cx, |repo| {
            let text = read(repo)?;
            Ok((DiffFile::parse(&text)?, text))
        });
    }

    /// Shows a file git could not merge, with its conflicts to settle.
    pub fn show_conflicts(&mut self, path: String, cx: &mut Context<Self>) {
        self.show_files(cx, move |repo| {
            let text = std::fs::read_to_string(repo.root.join(&path))?;
            Ok((vec![DiffFile::parse_conflicts(path, &text)?], text))
        });
    }

    fn show_files(
        &mut self,
        cx: &mut Context<Self>,
        read: impl FnOnce(&Repo) -> anyhow::Result<(Vec<DiffFile>, String)> + Send + 'static,
    ) {
        let repo = self.repo.clone();
        let reading =
            cx.background_spawn(async move { read(&repo).map(|(shown, text)| (shown, parse_diff(&text), text)) });
        self._diff = cx.spawn(async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |this, cx| match read {
                Ok((shown, files, text)) => this.patch.show(text, files, shown, cx),
                Err(error) => fail(format!("{error:#}"), cx),
            });
        });
    }

    pub fn clear_diff(&mut self, cx: &mut Context<Self>) {
        self._diff = Task::ready(());
        self.patch.clear(cx);
    }

    /// Writes a file whose last conflict was settled, and stages it.
    pub fn diff_event(&mut self, view: Entity<DiffState>, event: &DiffEvent, cx: &mut Context<Self>) {
        if let DiffEvent::ConflictResolved(path, _) = event
            && let Some(text) = view.read(cx).resolved_text(path)
        {
            let path = path.to_string();
            self.run("Settling", cx, move |repo| {
                std::fs::write(repo.root.join(&path), text)?;
                repo.stage(&[&path])
            });
        }
    }

    /// Draws the diff. `staged` says which side it is of, for a change in the checkout, and is `None` for a commit's.
    pub fn render_diff(&self, staged: Option<bool>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let diff = Diff::new(&self.patch.view).size_full();
        let (Some(staged), Some(file)) = (staged, self.patch.files.first()) else { return diff };
        let act = if staged { Act::Unstage } else { Act::Stage };
        let lines = self.patch.selected(cx).map_or(0, |(_, range)| count(file, &range));
        let (markers, buttons) = (cx.entity(), cx.entity());
        diff.gutter_markers((0..file.hunks.len()).filter_map(|hunk| {
            let marker = self.patch.marker(hunk, 0, hunk, 0, cx)?;
            Some(marker.with_label(format!("{} this hunk", act.name())))
        }))
        .render_gutter_marker(move |marker, _, cx| {
            let ElementId::Integer(hunk) = *marker.id() else { return div().into_any_element() };
            let hunk = hunk as usize;
            let (this, discard) = (markers.clone(), markers.clone());
            // Boxed and colored, so it is not taken for the sign of a changed line.
            let icon = if staged { IconName::SquareMinus } else { IconName::SquarePlus };
            let button = icon_button("act", icon, marker.label().clone()).text_color(cx.theme().primary);
            let button = button.on_click(move |_, window, cx| {
                this.update(cx, |this, cx| this.act(act, move |at, _| at == hunk, window, cx));
            });
            if staged {
                return button.into_any_element();
            }
            div()
                .id(marker.id().clone())
                .child(button)
                .context_menu(move |menu, _, _| {
                    let this = discard.clone();
                    menu.item(PopupMenuItem::new("Discard this hunk").on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| this.act(Act::Discard, move |at, _| at == hunk, window, cx));
                    }))
                })
                .into_any_element()
        })
        .render_header_suffix(move |_, _, _| {
            let button = |act: Act| {
                let (this, words) = (buttons.clone(), format!("{} {}", act.name(), these_lines(lines)));
                Button::new(act.name()).ghost().xsmall().label(words).on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| {
                        if let Some((file, range)) = this.patch.selected(cx) {
                            let file = this.patch.files[file].clone();
                            this.act(act, move |hunk, line| covered(&file, &range)(hunk, line), window, cx);
                        }
                    });
                })
            };
            let acts = if staged { vec![Act::Unstage] } else { vec![Act::Discard, Act::Stage] };
            h_flex().gap_1().children((lines > 0).then(|| acts.into_iter().map(button)).into_iter().flatten())
        })
    }

    /// Stages, unstages or discards some of the changed lines, given as hunk and line.
    fn act(&mut self, act: Act, chosen: impl Fn(usize, usize) -> bool, window: &mut Window, cx: &mut Context<Self>) {
        let (to_index, reverse) = (act != Act::Discard, act != Act::Stage);
        let Some(patch) = self.patch.files.first().and_then(|file| file.patch(chosen, reverse)) else { return };
        let work = move |repo: &Repo| repo.apply(&patch, to_index, reverse);
        if act == Act::Discard {
            let detail = "They are not in a commit, so they cannot be brought back.";
            self.run_if_sure("Discard these changes?".into(), detail, &["Discard"], window, cx, work);
        } else {
            self.run(act.name(), cx, work);
        }
    }
}
