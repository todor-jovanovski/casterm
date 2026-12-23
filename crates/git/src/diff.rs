//! Diffs as files, hunks and lines, and the patches that stage only some of them.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    /// Everything before the first hunk, which a patch of some of its hunks needs too.
    header: String,
    pub hunks: Vec<Hunk>,
    pub binary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: usize,
    pub new_start: usize,
    /// What git writes after the ranges: the function or section the hunk is in.
    pub section: String,
    pub lines: Vec<DiffLine>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub origin: Origin,
    pub text: String,
    pub old: Option<usize>,
    pub new: Option<usize>,
    /// Whether the file ends here without a newline.
    pub no_newline: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Context,
    Added,
    Removed,
}

pub fn parse_diff(diff: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let (mut old, mut new) = (0, 0);
    for line in diff.split_inclusive('\n') {
        let text = line.trim_end_matches('\n');
        if text.starts_with("diff --git ") {
            let path = text.rsplit_once(" b/").map_or("", |(_, path)| path);
            files.push(FileDiff { path: path.into(), header: line.into(), ..FileDiff::default() });
            continue;
        }
        let Some(file) = files.last_mut() else { continue };
        if let Some((old_start, new_start, section)) = hunk_header(text) {
            (old, new) = (old_start, new_start);
            file.hunks.push(Hunk { old_start, new_start, section, lines: Vec::new() });
            continue;
        }
        let Some(hunk) = file.hunks.last_mut() else {
            file.binary |= text.starts_with("Binary files") || text.starts_with("GIT binary patch");
            file.header.push_str(line);
            continue;
        };
        let (origin, content) = match text.chars().next() {
            Some('+') => (Origin::Added, &text[1..]),
            Some('-') => (Origin::Removed, &text[1..]),
            Some('\\') => {
                if let Some(last) = hunk.lines.last_mut() {
                    last.no_newline = true;
                }
                continue;
            }
            Some(' ') => (Origin::Context, &text[1..]),
            _ => (Origin::Context, text),
        };
        let number = |counter: &mut usize, counts: bool| {
            counts.then(|| {
                *counter += 1;
                *counter - 1
            })
        };
        let line = DiffLine {
            origin,
            text: content.into(),
            old: number(&mut old, origin != Origin::Added),
            new: number(&mut new, origin != Origin::Removed),
            no_newline: false,
        };
        hunk.lines.push(line);
    }
    files
}

fn hunk_header(line: &str) -> Option<(usize, usize, String)> {
    let (ranges, section) = line.strip_prefix("@@ -")?.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let start = |range: &str| range.split(',').next()?.parse().ok();
    Some((start(old)?, start(new)?, section.trim().into()))
}

impl FileDiff {
    pub fn counts(&self) -> (usize, usize) {
        let count =
            |origin| self.hunks.iter().flat_map(|hunk| &hunk.lines).filter(|line| line.origin == origin).count();
        (count(Origin::Added), count(Origin::Removed))
    }

    /// A patch of one hunk, or of only some of its lines. `reverse` says the patch is to be taken back, so a line
    /// that is left out counts as it is in the new file rather than in the old one.
    pub fn patch(&self, hunk: usize, only: Option<&[usize]>, reverse: bool) -> Option<String> {
        let hunk = self.hunks.get(hunk)?;
        let chosen = |index: usize| only.is_none_or(|only| only.contains(&index));
        let (mut old_count, mut new_count, mut body) = (0, 0, String::new());
        for (index, line) in hunk.lines.iter().enumerate() {
            let sign = match line.origin {
                Origin::Context => ' ',
                Origin::Added if chosen(index) => '+',
                Origin::Removed if chosen(index) => '-',
                Origin::Added if reverse => ' ',
                Origin::Removed if !reverse => ' ',
                _ => continue,
            };
            old_count += usize::from(sign != '+');
            new_count += usize::from(sign != '-');
            body.push(sign);
            body.push_str(&line.text);
            body.push('\n');
            if line.no_newline {
                body.push_str("\\ No newline at end of file\n");
            }
        }
        Some(format!("{}@@ -{},{old_count} +{},{new_count} @@\n{body}", self.header, hunk.old_start, hunk.new_start))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::{ChangeKind, Repo};

    fn repository() -> (tempfile::TempDir, Repo) {
        let folder = tempfile::tempdir().unwrap();
        let git = |arguments: &[&str]| {
            let done = std::process::Command::new("git").args(arguments).current_dir(folder.path()).output().unwrap();
            assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "a@b.c"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "commit.gpgsign", "false"]);
        // The user's own hooks have no say in a repository made for a test.
        git(&["config", "core.hooksPath", "/dev/null"]);
        let repo = Repo { root: folder.path().to_owned() };
        (folder, repo)
    }

    #[test]
    fn single_lines_of_a_hunk_are_staged_and_the_rest_stays() {
        let (folder, repo) = repository();
        let file = folder.path().join("a.txt");
        std::fs::write(&file, "one\ntwo\nthree\n").unwrap();
        repo.stage(&["a.txt"]).unwrap();
        repo.commit("First", false).unwrap();
        std::fs::write(&file, "ONE\ntwo\nthree\nfour\n").unwrap();

        let diff = parse_diff(&repo.diff("a.txt", false).unwrap());
        assert_eq!(diff[0].counts(), (2, 1));
        let four = diff[0].hunks[0].lines.iter().position(|line| line.text == "four").unwrap();
        repo.apply(&diff[0].patch(0, Some(&[four]), false).unwrap(), true, false).unwrap();
        assert_eq!(repo.run(&["show", ":a.txt"]).unwrap(), "one\ntwo\nthree\nfour\n");

        let status = repo.status().unwrap();
        assert_eq!(status.changes[0].staged, Some(ChangeKind::Modified));
        assert_eq!(status.changes[0].unstaged, Some(ChangeKind::Modified));
        assert_eq!(repo.log(10, None, "").unwrap()[0].subject, "First");
        assert_eq!(repo.file_at("HEAD", Path::new("a.txt")).unwrap(), "one\ntwo\nthree\n");
    }
}
