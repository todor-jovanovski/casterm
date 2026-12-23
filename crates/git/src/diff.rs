//! Diffs as files, hunks and lines, and the patches that stage only some of them.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    /// Everything before the first hunk, which a patch of some of its hunks needs too.
    header: String,
    pub hunks: Vec<Hunk>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: usize,
    pub new_start: usize,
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
        if let Some((old_start, new_start)) = hunk_header(text) {
            (old, new) = (old_start, new_start);
            file.hunks.push(Hunk { old_start, new_start, lines: Vec::new() });
            continue;
        }
        let Some(hunk) = file.hunks.last_mut() else {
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

fn hunk_header(line: &str) -> Option<(usize, usize)> {
    let (ranges, _) = line.strip_prefix("@@ -")?.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let start = |range: &str| range.split(',').next()?.parse().ok();
    Some((start(old)?, start(new)?))
}

impl FileDiff {
    /// Where a line is, as hunk and line, by its number in the old file or in the new one.
    pub fn find(&self, origin: Origin, number: usize) -> Option<(usize, usize)> {
        let in_hunk = |hunk: &Hunk| {
            hunk.lines.iter().position(|line| match origin {
                Origin::Removed => line.old == Some(number),
                _ => line.new == Some(number),
            })
        };
        self.hunks.iter().enumerate().find_map(|(at, hunk)| Some((at, in_hunk(hunk)?)))
    }

    /// A patch of the changed lines that `chosen` takes, by hunk and line, or `None` when it takes none. `reverse` says
    /// the patch is to be taken back, so a line that is left out counts as it is in the new file, not in the old one.
    pub fn patch(&self, chosen: impl Fn(usize, usize) -> bool, reverse: bool) -> Option<String> {
        let hunks = self.hunks.iter().enumerate();
        let hunks: String = hunks.filter_map(|(at, hunk)| hunk.patch(|line| chosen(at, line), reverse)).collect();
        (!hunks.is_empty()).then(|| format!("{}{hunks}", self.header))
    }
}

impl Hunk {
    fn patch(&self, chosen: impl Fn(usize) -> bool, reverse: bool) -> Option<String> {
        let (mut old_count, mut new_count, mut changes, mut body) = (0, 0, 0, String::new());
        for (index, line) in self.lines.iter().enumerate() {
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
            changes += usize::from(sign != ' ');
            body.push(sign);
            body.push_str(&line.text);
            body.push('\n');
            if line.no_newline {
                body.push_str("\\ No newline at end of file\n");
            }
        }
        let head = format!("@@ -{},{old_count} +{},{new_count} @@\n", self.old_start, self.new_start);
        (changes > 0).then_some(head + &body)
    }
}

#[cfg(test)]
mod tests {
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
        let (_, four) = diff[0].find(Origin::Added, 4).unwrap();
        assert_eq!(diff[0].hunks[0].lines[four].text, "four");
        repo.apply(&diff[0].patch(|_, line| line == four, false).unwrap(), true, false).unwrap();
        assert_eq!(repo.run(&["show", ":a.txt"]).unwrap(), "one\ntwo\nthree\nfour\n");
        assert_eq!(diff[0].patch(|_, _| false, false), None);

        let status = repo.status().unwrap();
        assert_eq!(status.changes[0].staged, Some(ChangeKind::Modified));
        assert_eq!(status.changes[0].unstaged, Some(ChangeKind::Modified));
        assert_eq!(repo.log(10, "").unwrap()[0].subject(), "First");
    }
}
