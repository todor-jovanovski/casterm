//! A diff as panes show it: the kit's view of it, beside the pieces that something can be done with.

use casterm_git::{ChangeKind, FileDiff, Origin};
use casterm_proto::PaneId;
use gpui_kit::component::diff::{
    Diff, DiffFile, DiffFileStatus, DiffGutterMarker, DiffLinePosition, DiffLineRange, DiffMode, DiffSide, DiffState,
};
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::*;

use super::InLight;
use crate::ui::Looks;
use crate::window::hub::tell_agent_near;
use crate::window::theme::ActiveTones;

pub struct Patch {
    text: String,
    /// As the view has them, in its order.
    pub files: Vec<FileDiff>,
    pub view: Entity<DiffState>,
    light: InLight,
}

/// The height of the header the view keeps in sight over the first rows, and that of a row by the size of its text.
const PINNED: Pixels = px(26.0);
const ROW: f32 = 1.6;

impl Patch {
    pub fn new(light: InLight, cx: &mut App) -> Self {
        Self { text: String::new(), files: Vec::new(), view: cx.new(|cx| DiffState::new([], cx)), light }
    }

    /// Draws it on the pane, as if it had no surface of its own. The header it keeps in sight needs one.
    pub fn draw(&self, cx: &App) -> Diff {
        Diff::new(&self.view).size_full().border_0().bg(self.light.surface(cx))
    }

    /// Shows another diff, at the line the user is at or what follows it now.
    pub fn show(&mut self, text: String, files: Vec<FileDiff>, shown: Vec<DiffFile>, cx: &mut App) {
        // The same diff keeps its place, and what is selected in it.
        if text == self.text {
            return;
        }
        (self.text, self.files) = (text, files);
        self.view.update(cx, |view, cx| {
            let first = view.files().first().and_then(|file| file.source_lines().next()).map(|(place, _)| place);
            let top = view.top_visible_line(DiffSide::Modified).filter(|top| Some(top) != first.as_ref());
            let covered = (PINNED / (cx.theme().mono_font_size * ROW)).ceil() as usize;
            view.set_files(shown, cx);
            let Some(top) = top else { return };
            if view.files().iter().any(|file| file.path() == top.path()) {
                if let Some(line) = line_below(&display_rows(&self.files, view), &top, covered) {
                    view.scroll_to_line(line, cx);
                }
            // Git sorts files by their paths.
            } else if let Some(next) = view.files().iter().map(DiffFile::path).find(|path| *path > top.path()).cloned()
            {
                view.scroll_to_file(&next, cx);
            }
        });
    }

    pub fn clear(&mut self, cx: &mut App) {
        self.show(String::new(), Vec::new(), Vec::new(), cx);
    }

    /// The path the view has a file under, which every place in it goes by.
    fn path(&self, file: usize, cx: &App) -> Option<SharedString> {
        self.view.read(cx).files().get(file).map(|file| file.path().clone())
    }

    /// The file with a path of the view's.
    pub fn index(&self, path: &str, cx: &App) -> Option<usize> {
        self.view.read(cx).files().iter().position(|file| file.path() == path)
    }

    /// The file the user has selected lines of, and which lines that takes.
    pub fn selected(&self, cx: &App) -> Option<(usize, DiffLineRange)> {
        let range = self.view.read(cx).selected_lines()?;
        Some((self.index(range.path(), cx)?, range))
    }

    /// A place in the gutter for something to do with a run of changed lines, beside its first one.
    pub fn marker(&self, id: usize, file: usize, hunk: usize, line: usize, cx: &App) -> Option<DiffGutterMarker> {
        let first = self.files[file].hunks[hunk].lines[line..].iter().find(|line| line.origin != Origin::Context)?;
        let (side, number) = match first.origin {
            Origin::Removed => (DiffSide::Original, first.old?),
            _ => (DiffSide::Modified, first.new?),
        };
        Some(DiffGutterMarker::new(id, DiffLinePosition::new(self.path(file, cx)?, side, number)))
    }

    /// Puts the selected lines with their place into the prompt of the agent nearest to a pane, and goes there.
    pub fn tell_agent(&self, pane: PaneId, cx: &mut App) {
        let view = self.view.read(cx);
        let Some(range) = view.selected_lines() else { return };
        let (path, text) = (range.path(), view.selected_text(cx));
        let place = match (range.side(), range.end_side()) {
            (DiffSide::Modified, DiffSide::Modified) if range.start() == range.end() => format!(":{}", range.start()),
            (DiffSide::Modified, DiffSide::Modified) => format!(":{}-{}", range.start(), range.end()),
            (DiffSide::Original, DiffSide::Original) => " (as it was before)".to_owned(),
            _ => " (before and after)".to_owned(),
        };
        tell_agent_near(pane, format!("{path}{place}\n```\n{}\n```\n", text.trim_end()), cx);
    }

    /// The files as rows, which a click scrolls to.
    pub fn file_rows(&self, cx: &App) -> Vec<Stateful<Div>> {
        let files = self.view.read(cx).files().iter().enumerate();
        let row = |(index, file): (usize, &DiffFile)| {
            let (kind, path) = (kind_of(file), file.path().clone());
            let view = self.view.clone();
            h_flex()
                .id(("file", index))
                .flex_none()
                .mx_1()
                .px_2()
                .h(px(26.0))
                .gap_2()
                .rounded(cx.theme().radius)
                .choice(false, cx)
                .child(kind_letter(kind, cx))
                .child(file_name(&path, cx))
                .on_click(move |_, _, cx| view.update(cx, |view, cx| view.scroll_to_file(&path, cx)))
        };
        files.map(row).collect()
    }
}

/// The rows the view draws, with the line in each, but for the headers.
fn display_rows(files: &[FileDiff], view: &DiffState) -> Vec<Option<DiffLinePosition>> {
    let split = view.mode() == DiffMode::Split;
    let mut rows = Vec::new();
    for (file, shown) in files.iter().zip(view.files()) {
        let path = shown.path();
        rows.push(None);
        if view.is_file_collapsed(path) {
            continue;
        }
        for hunk in &file.hunks {
            rows.push(None);
            // Side by side, what was added is level with what was removed.
            let mut level = rows.len();
            for line in &hunk.lines {
                let (side, number) =
                    if line.new.is_some() { (DiffSide::Modified, line.new) } else { (DiffSide::Original, line.old) };
                let place = number.map(|number| DiffLinePosition::new(path.clone(), side, number));
                match rows.get_mut(level) {
                    Some(row) if split && line.origin == Origin::Added => *row = place,
                    _ => rows.push(place),
                }
                match line.origin {
                    Origin::Context => level = rows.len(),
                    Origin::Added => level += 1,
                    Origin::Removed => {}
                }
            }
        }
    }
    rows
}

/// The line to scroll to, so that it is below the header that covers some rows and `top` is the first of these.
fn line_below(rows: &[Option<DiffLinePosition>], top: &DiffLinePosition, covered: usize) -> Option<DiffLinePosition> {
    // The line itself, or the next of its file when it is gone, or else the last one.
    let of_file = |place: &&DiffLinePosition| place.path() == top.path() && place.side() == DiffSide::Modified;
    let mut lines = rows.iter().enumerate().filter_map(|(at, row)| Some((at, row.as_ref().filter(of_file)?.line())));
    let index = lines.clone().find(|(_, line)| *line >= top.line()).or_else(|| lines.next_back())?.0;
    (index..=index + covered).rev().find_map(|row| rows.get(row)?.clone())
}

fn kind_of(file: &DiffFile) -> ChangeKind {
    match file.status() {
        DiffFileStatus::Added => ChangeKind::Added,
        DiffFileStatus::Deleted => ChangeKind::Deleted,
        DiffFileStatus::Renamed | DiffFileStatus::Copied => ChangeKind::Renamed,
        _ => ChangeKind::Modified,
    }
}

/// A file by its name, with its folder behind it.
pub fn file_name(path: &str, cx: &App) -> Div {
    // Another repository in this one is a folder, which ends with a slash.
    let shown = path.trim_end_matches('/');
    let (folder, name) = shown.rsplit_once('/').unwrap_or(("", shown));
    h_flex()
        .flex_1()
        .min_w_0()
        .gap(px(6.0))
        .child(div().flex_none().max_w(relative(0.8)).truncate().child(name.to_owned()))
        .child(div().flex_1().truncate().text_size(px(12.0)).text_color(cx.tones().ink.faint).child(folder.to_owned()))
}

/// How a file changed, as a letter in its color. Amber is for agents that ask, so what changed is blue.
pub fn kind_letter(kind: ChangeKind, cx: &App) -> Div {
    let color = match kind {
        ChangeKind::Added | ChangeKind::Untracked => cx.theme().success,
        ChangeKind::Deleted | ChangeKind::Conflicted => cx.theme().danger,
        ChangeKind::Modified => cx.theme().blue,
        ChangeKind::Renamed => cx.theme().cyan,
    };
    div().flex_none().w(px(12.0)).text_xs().text_color(color).child(kind.letter())
}

/// Which changed lines a selection covers: those of its side, or all between its ends when it reaches from the old side
/// to the new one.
pub fn covered<'a>(file: &'a FileDiff, range: &DiffLineRange) -> impl Fn(usize, usize) -> bool + use<'a> {
    let origin = |side| if side == DiffSide::Original { Origin::Removed } else { Origin::Added };
    let (from, to) = (origin(range.side()), origin(range.end_side()));
    let ends = file.find(from, range.start()).zip(file.find(to, range.end()));
    move |hunk, line| {
        let of = file.hunks[hunk].lines[line].origin;
        let of_side = if from == to { of == from } else { of != Origin::Context };
        of_side && ends.is_some_and(|(first, last)| (first..=last).contains(&(hunk, line)))
    }
}

/// How many changed lines a selection covers.
pub fn count(file: &FileDiff, range: &DiffLineRange) -> usize {
    let covered = covered(file, range);
    let lines = file.hunks.iter().enumerate().flat_map(|(at, hunk)| (0..hunk.lines.len()).map(move |line| (at, line)));
    lines.filter(|(hunk, line)| covered(*hunk, *line)).count()
}

/// Some lines, as a button names them.
pub fn these_lines(count: usize) -> String {
    if count == 1 { "this line".to_owned() } else { format!("these {count} lines") }
}
