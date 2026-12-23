//! Diffs as files, hunks and lines, and what a file is with only some of them.

use std::borrow::Cow;
use std::ops::Range;

use similar::DiffOp;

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
            files.push(FileDiff { header: line.into(), ..FileDiff::default() });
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
    for file in &mut files {
        file.path = path_of(&file.header).unwrap_or_default();
    }
    files
}

/// The path a diff's header is about: the file as it is now, or as it was when it is gone.
fn path_of(header: &str) -> Option<String> {
    let after = |start: &str| header.lines().find_map(|line| named(line.strip_prefix(start)?));
    let of_side = |start: &str| after(start)?.split_once('/').map(|(_, path)| path.to_owned());
    // Without lines of its own a file is only in the first line, as two names of one length.
    let twice = || {
        let names = header.lines().next()?.strip_prefix("diff --git ")?;
        named(names.get(names.len() / 2 + 1..)?)?.split_once('/').map(|(_, path)| path.to_owned())
    };
    of_side("+++ ")
        .or_else(|| of_side("--- "))
        .or_else(|| after("rename to "))
        .or_else(|| after("copy to "))
        .or_else(twice)
}

/// A name as git writes it: in quotes when it has unusual characters, and before a tab when it has spaces.
fn named(written: &str) -> Option<String> {
    let written = written.strip_suffix('\t').unwrap_or(written);
    let Some(quoted) = written.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) else {
        return (written != "/dev/null").then(|| written.to_owned());
    };
    let (mut name, mut bytes) = (Vec::new(), quoted.bytes());
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            name.push(byte);
            continue;
        }
        name.push(match bytes.next()? {
            b'a' => 7,
            b'b' => 8,
            b't' => b'\t',
            b'n' => b'\n',
            b'v' => 11,
            b'f' => 12,
            b'r' => b'\r',
            first @ b'0'..=b'7' => {
                let digits = [first, bytes.next()?, bytes.next()?];
                digits.iter().fold(0_u32, |code, digit| code * 8 + u32::from(digit - b'0')) as u8
            }
            other => other,
        });
    }
    Some(String::from_utf8_lossy(&name).into_owned())
}

fn hunk_header(line: &str) -> Option<(usize, usize)> {
    let (ranges, _) = line.strip_prefix("@@ -")?.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let start = |range: &str| range.split(',').next()?.parse().ok();
    Some((start(old)?, start(new)?))
}

impl FileDiff {
    pub fn is_new(&self) -> bool {
        self.header.contains("\nnew file mode ")
    }

    pub fn is_deleted(&self) -> bool {
        self.header.contains("\ndeleted file mode ")
    }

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

    /// Its changes, each a run of changed lines with nothing between them, as hunk and lines.
    pub fn changes(&self) -> Vec<(usize, Range<usize>)> {
        let of_hunk = |(at, hunk): (usize, &Hunk)| {
            let mut changes: Vec<(usize, Range<usize>)> = Vec::new();
            for (line, _) in hunk.lines.iter().enumerate().filter(|(_, line)| line.origin != Origin::Context) {
                match changes.last_mut() {
                    Some((_, lines)) if lines.end == line => lines.end += 1,
                    _ => changes.push((at, line..line + 1)),
                }
            }
            changes
        };
        self.hunks.iter().enumerate().flat_map(of_hunk).collect()
    }

    /// The file as it is now with the lines that `chosen` takes as they were in the old one, and how many changes could
    /// not be found in it. `new` is the file the diff leads to, which the one of now may have left behind since. `None`
    /// when `new` is another file than the diff's.
    pub(crate) fn reverted(
        &self,
        [old, new, now]: [&[u8]; 3],
        chosen: impl Fn(usize, usize) -> bool,
    ) -> Option<(Vec<u8>, usize)> {
        let of_new = || self.hunks.iter().flat_map(|hunk| &hunk.lines).filter(|line| line.new.is_some());
        // Git may give a file other line endings on disk than in its own copies, which the diff is of.
        let returns = has_returns(now) && !of_new().any(|line| line.text.ends_with('\r'));
        let (old, new) = (lines(old, returns), lines(new, returns));
        let now = lines(now, false);
        let is = |line: &[u8], text: &str| {
            let line = String::from_utf8_lossy(line.strip_suffix(b"\n").unwrap_or(line));
            line == text || line.strip_suffix('\r') == Some(text)
        };
        if !of_new().all(|line| line.new.and_then(|at| new.get(at - 1)).is_some_and(|it| is(it, &line.text))) {
            return None;
        }

        let runs = (new != now).then(|| similar::capture_diff_slices(similar::Algorithm::Patience, &new, &now));
        // Where lines of the new file are now, if they are still together.
        let place = |lines: &Range<usize>| {
            let Some(runs) = &runs else { return Some(lines.start) };
            let kept = runs.iter().find_map(|run| match run {
                DiffOp::Equal { old_index, new_index, len } => {
                    let run = *old_index..old_index + len;
                    let holds = run.start <= lines.start && lines.end <= run.end && !lines.is_empty();
                    holds.then(|| new_index + lines.start - run.start)
                }
                _ => None,
            });
            kept.or_else(|| only(&new, &new[lines.clone()]).and_then(|_| only(&now, &new[lines.clone()])))
        };
        // Where lines were removed there is a gap, which is still there while the lines around it are together.
        let gap = |at: usize| {
            let around = at.saturating_sub(1)..(at + 1).min(new.len());
            let start = if around.is_empty() { now.is_empty().then_some(0)? } else { place(&around)? };
            let place = start + at - around.start;
            let at_an_end = (at > 0 || place == 0) && (at < new.len() || place == now.len());
            at_an_end.then_some(place)
        };

        let (mut replaced, mut lost) = (Vec::new(), 0);
        for (at, changed) in self.changes() {
            let hunk = &self.hunks[at];
            if !changed.clone().any(|line| chosen(at, line)) {
                continue;
            }
            let start = hunk.new_index(changed.start);
            let added = hunk.lines[changed.clone()].iter().filter(|line| line.origin == Origin::Added).count();
            let there = start..start + added;
            let Some(place) = (if added > 0 { place(&there) } else { gap(start) }) else {
                lost += 1;
                continue;
            };
            let mut instead = Vec::new();
            for index in changed {
                let line = &hunk.lines[index];
                match (line.old, line.new) {
                    (Some(number), None) if chosen(at, index) => instead.push(&old.get(number - 1)?[..]),
                    (None, Some(number)) if !chosen(at, index) => instead.push(&new[number - 1][..]),
                    _ => {}
                }
            }
            replaced.push((place..place + added, instead));
        }
        replaced.sort_by_key(|(lines, _)| (lines.start, lines.end));

        let (mut text, mut from) = (Text { bytes: Vec::new(), returns }, 0);
        for (lines, instead) in replaced {
            // Two that would replace the same lines cannot both be right.
            let Some(before) = now.get(from..lines.start) else {
                lost += 1;
                continue;
            };
            before.iter().for_each(|line| text.push(line));
            instead.iter().for_each(|line| text.push(line));
            from = lines.end;
        }
        now[from..].iter().for_each(|line| text.push(line));
        Some((text.bytes, lost))
    }

    /// A patch of the changed lines that `chosen` takes, by hunk and line, or `None` when it takes none. `reverse` says
    /// the patch is to be taken back, so a line that is left out counts as it is in the new file, not in the old one.
    pub fn patch(&self, chosen: impl Fn(usize, usize) -> bool, reverse: bool) -> Option<String> {
        let hunks = self.hunks.iter().enumerate();
        let hunks: String = hunks.filter_map(|(at, hunk)| hunk.patch(|line| chosen(at, line), reverse)).collect();
        (!hunks.is_empty()).then(|| format!("{}{hunks}", self.header))
    }
}

/// Whether every line that ends does so with a carriage return too.
fn has_returns(text: &[u8]) -> bool {
    let mut ends = text.split_inclusive(|byte| *byte == b'\n').filter(|line| line.ends_with(b"\n")).peekable();
    ends.peek().is_some() && ends.all(|line| line.ends_with(b"\r\n"))
}

/// Whether a file on disk is git's copy of it, but for line endings that git may have changed.
pub(crate) fn is_same_text(file: &[u8], copy: &[u8]) -> bool {
    file == copy || has_returns(file) && !copy.contains(&b'\r') && lines(copy, true).concat() == file
}

/// A text's lines with their ends, which get a carriage return where they lack one and should have it.
fn lines(text: &[u8], returns: bool) -> Vec<Cow<'_, [u8]>> {
    let line = |line| match <[u8]>::strip_suffix(line, b"\n") {
        Some(bare) if returns && !bare.ends_with(b"\r") => Cow::Owned([bare, b"\r\n"].concat()),
        _ => Cow::Borrowed(line),
    };
    text.split_inclusive(|byte| *byte == b'\n').map(line).collect()
}

/// The only place some lines are at, if there is one.
fn only(text: &[Cow<'_, [u8]>], lines: &[Cow<'_, [u8]>]) -> Option<usize> {
    let mut places = text.windows(lines.len().max(1)).enumerate().filter(|(_, there)| *there == lines);
    let (place, _) = places.next()?;
    places.next().is_none().then_some(place)
}

/// A text put together from lines.
struct Text {
    bytes: Vec<u8>,
    returns: bool,
}

impl Text {
    fn push(&mut self, line: &[u8]) {
        // The last line of a text may have no end, and not be the last one here.
        if self.bytes.last().is_some_and(|last| *last != b'\n') {
            self.bytes.extend(if self.returns { &b"\r\n"[..] } else { b"\n" });
        }
        self.bytes.extend(line);
    }
}

impl Hunk {
    /// Where one of its lines is in the new file, from 0, or where it would be if it was removed.
    fn new_index(&self, line: usize) -> usize {
        // Without a line of the new file, git gives the one before the hunk.
        let start = if self.lines.iter().any(|line| line.new.is_some()) { self.new_start - 1 } else { self.new_start };
        start + self.lines[..line].iter().filter(|line| line.new.is_some()).count()
    }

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
pub(crate) mod tests {
    use super::*;
    use crate::{ChangeKind, Repo};

    pub(crate) fn repository() -> (tempfile::TempDir, Repo) {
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
