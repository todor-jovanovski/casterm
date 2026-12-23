//! What changed in a checkout and where its branch stands.

use std::collections::HashMap;

use anyhow::Result;

use crate::Repo;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// The commit the checkout is on.
    pub head: String,
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub changes: Vec<Change>,
    /// What git is in the middle of.
    pub operation: Option<Operation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    /// Where the file was before it was renamed.
    pub from: Option<String>,
    pub staged: Option<ChangeKind>,
    pub unstaged: Option<ChangeKind>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

impl ChangeKind {
    pub(crate) fn of(letter: char) -> Option<Self> {
        Some(match letter {
            'A' => Self::Added,
            'M' | 'T' => Self::Modified,
            'D' => Self::Deleted,
            'R' | 'C' => Self::Renamed,
            'U' => Self::Conflicted,
            _ => return None,
        })
    }

    pub fn letter(self) -> &'static str {
        match self {
            Self::Added => "A",
            Self::Modified => "M",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Untracked => "?",
            Self::Conflicted => "!",
        }
    }
}

impl Repo {
    pub fn status(&self) -> Result<Status> {
        let output = self.run(&["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"])?;
        let mut status = parse(&output);
        status.operation = self.operation();
        Ok(status)
    }

    /// How many lines were added to each file since the last commit, and how many were removed, staged or not.
    pub fn counts(&self) -> HashMap<String, (usize, usize)> {
        // Before the first commit there is nothing to count from.
        let counts = self.run(&["diff", "--numstat", "-z", "--no-renames", "--no-ext-diff", "HEAD"]);
        counts.map(|counts| parse_counts(&counts)).unwrap_or_default()
    }

    fn operation(&self) -> Option<Operation> {
        let (_, git) = crate::git_folder(&self.root)?;
        [
            ("rebase-merge", Operation::Rebase),
            ("rebase-apply", Operation::Rebase),
            ("MERGE_HEAD", Operation::Merge),
            ("CHERRY_PICK_HEAD", Operation::CherryPick),
            ("REVERT_HEAD", Operation::Revert),
        ]
        .into_iter()
        .find(|(file, _)| git.join(file).exists())
        .map(|(_, operation)| operation)
    }

    /// Goes on with what git is in the middle of, or gives it up.
    pub fn finish(&self, operation: Operation, abort: bool) -> Result<()> {
        let command = match operation {
            Operation::Merge => "merge",
            Operation::Rebase => "rebase",
            Operation::CherryPick => "cherry-pick",
            Operation::Revert => "revert",
        };
        self.run(&[command, if abort { "--abort" } else { "--continue" }]).map(drop)
    }
}

fn parse_counts(output: &str) -> HashMap<String, (usize, usize)> {
    let count = |line: &str| {
        let mut parts = line.splitn(3, '\t');
        // A picture has no lines, and dashes for their number.
        let (added, removed) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        Some((parts.next()?.to_owned(), (added, removed)))
    };
    output.split('\0').filter_map(count).collect()
}

fn parse(output: &str) -> Status {
    let mut status = Status::default();
    let mut entries = output.split('\0');
    while let Some(entry) = entries.next() {
        let Some((kind, rest)) = entry.split_once(' ') else { continue };
        let states = |rest: &str| {
            let mut letters = rest.chars();
            (letters.next().and_then(ChangeKind::of), letters.next().and_then(ChangeKind::of))
        };
        match kind {
            "#" => match rest.split_once(' ') {
                Some(("branch.oid", commit)) => status.head = commit.into(),
                Some(("branch.head", name)) if name != "(detached)" => status.branch = Some(name.into()),
                Some(("branch.upstream", name)) => status.upstream = Some(name.into()),
                Some(("branch.ab", counts)) => {
                    let mut counts = counts.split(' ').map(|count| count[1..].parse().unwrap_or(0));
                    status.ahead = counts.next().unwrap_or(0);
                    status.behind = counts.next().unwrap_or(0);
                }
                _ => {}
            },
            // XY sub mH mI mW hH hI path
            "1" => {
                let (staged, unstaged) = states(rest);
                if let Some(path) = rest.splitn(8, ' ').nth(7) {
                    status.changes.push(Change { path: path.into(), from: None, staged, unstaged });
                }
            }
            // XY sub mH mI mW hH hI score path, and the old path as an entry of its own
            "2" => {
                let (staged, unstaged) = states(rest);
                let from = entries.next().map(Into::into);
                if let Some(path) = rest.splitn(9, ' ').nth(8) {
                    status.changes.push(Change { path: path.into(), from, staged, unstaged });
                }
            }
            // XY sub m1 m2 m3 mW h1 h2 h3 path
            "u" => {
                if let Some(path) = rest.splitn(10, ' ').nth(9) {
                    let unstaged = Some(ChangeKind::Conflicted);
                    status.changes.push(Change { path: path.into(), from: None, staged: None, unstaged });
                }
            }
            "?" => status.changes.push(Change {
                path: rest.into(),
                from: None,
                staged: None,
                unstaged: Some(ChangeKind::Untracked),
            }),
            _ => {}
        }
    }
    status.changes.sort_by(|a, b| a.path.cmp(&b.path));
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_read_every_file_with_lines() {
        let files = ["12\t3\tsrc/a b.rs", "-\t-\tlogo.png", "0\t7\tREADME.md", ""];
        let counts = parse_counts(&files.join("\0"));
        let expected = [("README.md".to_owned(), (0, 7)), ("src/a b.rs".to_owned(), (12, 3))];
        assert_eq!(counts, expected.into_iter().collect());
    }

    #[test]
    fn status_reads_branches_renames_and_paths_with_spaces() {
        let output = "# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
            1 M. N... 100644 100644 100644 a b src/a file.rs\0\
            2 R. N... 100644 100644 100644 a b R100 new.rs\0old.rs\0? notes.md\0";
        let status = parse(output);
        assert_eq!((status.branch.as_deref(), status.ahead, status.behind), (Some("main"), 2, 1));
        assert_eq!(status.head, "abc");
        let paths: Vec<_> =
            status.changes.iter().map(|change| (change.path.as_str(), change.from.as_deref())).collect();
        assert_eq!(paths, [("new.rs", Some("old.rs")), ("notes.md", None), ("src/a file.rs", None)]);
        assert_eq!(status.changes[2].staged, Some(ChangeKind::Modified));
        assert_eq!(status.changes[2].unstaged, None);
    }
}
