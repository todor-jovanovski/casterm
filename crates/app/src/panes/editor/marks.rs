//! What the gutter shows beside lines: breakpoints, where the debugger stopped, and what changed since the last commit.

use std::ops::Range;
use std::path::Path;

use casterm_git::{Origin, Repo, parse_diff};
use casterm_proto::debugger::{DebuggerState, Program};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::input::{LineDecoration, LineDecorationProvider};
use gpui_kit::*;

/// Breakpoints and the stopped line of one file, by rows from 0.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DebugMarks {
    /// Each with whether the debugger could set it.
    breakpoints: Vec<(usize, bool)>,
    stopped: Option<usize>,
}

impl DebugMarks {
    pub fn of(path: &Path, state: &DebuggerState) -> Self {
        let row = |line: u32| line.saturating_sub(1) as usize;
        let own = state.breakpoints.iter().filter(|it| it.path == path);
        let mut breakpoints: Vec<(usize, bool)> = own.map(|it| (row(it.line), it.verified)).collect();
        breakpoints.sort_unstable();
        let mut places = state.programs.iter().filter_map(Program::place);
        let stopped = places.find(|(file, _)| *file == path).map(|(_, line)| row(line));
        Self { breakpoints, stopped }
    }
}

impl LineDecorationProvider for DebugMarks {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let theme = cx.theme();
        let mut marks: Vec<LineDecoration> = self
            .breakpoints
            .iter()
            .filter(|(row, _)| rows.contains(row) && self.stopped != Some(*row))
            .map(|(row, verified)| {
                let color = if *verified { theme.danger } else { theme.muted_foreground };
                LineDecoration::new(*row)
                    .with_background(color.opacity(0.09))
                    .with_gutter_icon(IconName::CircleDot.path(), color)
            })
            .collect();
        if let Some(row) = self.stopped.filter(|row| rows.contains(row)) {
            marks.push(
                LineDecoration::new(row)
                    .with_background(theme.warning.opacity(0.2))
                    .with_gutter_icon(IconName::ArrowRight.path(), theme.warning),
            );
            marks.sort_by_key(|mark| mark.row());
        }
        marks
    }

    fn has_gutter_icons(&self) -> bool {
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Added,
    Modified,
    Removed,
}

/// The rows of a file that differ from the last commit; a row before which lines were removed is an empty range.
pub fn changes(path: &Path) -> Vec<(Range<usize>, Change)> {
    let Ok(repo) = Repo::at(path) else { return Vec::new() };
    let relative = path.strip_prefix(&repo.root).unwrap_or(path).to_string_lossy().into_owned();
    let Ok(diff) = repo.run(&["diff", "--no-ext-diff", "-U0", "HEAD", "--", &relative]) else { return Vec::new() };
    let hunks = parse_diff(&diff).into_iter().flat_map(|file| file.hunks);
    hunks
        .map(|hunk| {
            let count = |origin| hunk.lines.iter().filter(|line| line.origin == origin).count();
            let (added, removed) = (count(Origin::Added), count(Origin::Removed));
            // Without context, git gives the line before a removal.
            let start = if added == 0 { hunk.new_start } else { hunk.new_start.saturating_sub(1) };
            let change = match (added, removed) {
                (0, _) => Change::Removed,
                (_, 0) => Change::Added,
                _ => Change::Modified,
            };
            (start..start + added, change)
        })
        .collect()
}
