//! What changed since a commit, and reverting parts of it.
//!
//! The user's index is never touched: whatever needs one has its own.

use std::fs;
use std::ops::Range;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use tempfile::TempDir;

use crate::diff::is_same_text;
use crate::{FileDiff, Repo, parse_diff};

/// A commit and what came after it, up to another commit or to the files as they are now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub repo: Repo,
    pub base: String,
    pub to: Option<String>,
}

/// What a review shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    pub diff: String,
    /// New files that are too large to look through, with their sizes.
    pub left_out: Vec<(String, u64)>,
}

/// Larger files that git does not track are left out, as Castro leaves them out of its checkpoints.
const LARGEST: u64 = 10 << 20;
const CHANGED: &str = "it changed since";
const LINES_CHANGED: &str = "its lines changed since";

impl Repo {
    /// The commit that changes are counted from: for a branch, where this one left it.
    pub fn start_of(&self, base: &str) -> Result<String> {
        let commit = |name: &str| self.run(&["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")]);
        let branch = ["refs/heads/", "refs/remotes/"].iter().any(|kind| commit(&format!("{kind}{base}")).is_ok());
        let start = if branch { self.run(&["merge-base", base, "HEAD"]) } else { commit(base) };
        Ok(start.map_err(|_| anyhow::anyhow!("there is no commit {base}"))?.trim().to_owned())
    }

    fn untracked(&self) -> Result<Vec<String>> {
        let files = self.run(&["ls-files", "-z", "--others", "--exclude-standard"])?;
        // A repository in this one is listed as a folder.
        Ok(files.split_terminator('\0').filter(|path| !path.ends_with('/')).map(str::to_owned).collect())
    }
}

impl Review {
    /// Reads what changed, files that git does not track yet included.
    pub fn read(&self) -> Result<Changed> {
        const DIFF: [&str; 5] = ["diff", "--no-ext-diff", "--no-textconv", "--no-renames", "--submodule=short"];
        if let Some(to) = &self.to {
            let diff = self.repo.run(&[&DIFF[..], &[&self.base, to, "--"]].concat())?;
            return Ok(Changed { diff, left_out: Vec::new() });
        }
        let index = Index::new(&self.repo)?;
        let size = |path: &String| fs::symlink_metadata(self.repo.root.join(path)).map_or(0, |data| data.len());
        let (left_out, new): (Vec<_>, Vec<_>) =
            self.repo.untracked()?.into_iter().map(|path| (size(&path), path)).partition(|(size, _)| *size > LARGEST);
        index.show(&self.repo, new.iter().map(|(_, path)| path.as_str()), false)?;
        let read = || {
            let diff = self.repo.output(&[&DIFF[..], &[&self.base, "--"]].concat(), None, Some(&index.file))?;
            anyhow::Ok(String::from_utf8_lossy(&diff).into_owned())
        };
        let mut diff = read()?;
        // A file that has come to be ignored is no longer in any index, but it is not gone.
        let files = parse_diff(&diff);
        let gone = files.iter().filter(|file| file.is_deleted()).map(|file| file.path.as_str());
        let there: Vec<&str> = gone.filter(|path| self.repo.root.join(path).is_file()).collect();
        if !there.is_empty() {
            index.show(&self.repo, there.into_iter(), true)?;
            diff = read()?;
        }
        Ok(Changed { diff, left_out: left_out.into_iter().map(|(size, path)| (path, size)).collect() })
    }

    /// Reverts the changed lines of a file that `chosen` takes, by hunk and line. Whatever else changed in it since stays.
    pub fn revert(&self, file: &FileDiff, chosen: impl Fn(usize, usize) -> bool) -> Result<Reverted> {
        let path = self.repo.root.join(&file.path);
        let was = OnDisk::read(&path)?;
        let changes = file.changes();
        let taken = |(hunk, lines): &&(usize, Range<usize>)| lines.clone().any(|line| chosen(*hunk, line));
        let count = changes.iter().filter(taken).count();
        // Of a file that is gone, there is only all to bring back.
        let all =
            file.is_deleted() || changes.iter().all(|(hunk, lines)| lines.clone().all(|line| chosen(*hunk, line)));
        let (whole, left) = if all && self.is_as_left(file, &was)? {
            self.restore(file, &path, &was)?;
            (true, 0)
        } else {
            let OnDisk::File(now, mode) = &was else { bail!(CHANGED) };
            ensure!(!all || !file.is_new() && !file.is_deleted(), CHANGED);
            let old = if file.is_new() { Vec::new() } else { self.blob(&self.base, file)? };
            let new = self.to.as_ref().map(|to| self.blob(to, file)).transpose()?;
            let (text, left) = file.reverted([&old, new.as_ref().unwrap_or(now), now], chosen).context(CHANGED)?;
            ensure!(left < count, LINES_CHANGED);
            OnDisk::File(text, *mode).write(&path)?;
            (all && left == 0, left)
        };
        let undo = Undo { is: OnDisk::read(&path)?, path, was };
        Ok(Reverted { undo, changes: (!whole).then_some(count - left), left })
    }

    /// Whether a file is still what the review shows; one that ends at the files as they are now shows nothing else.
    fn is_as_left(&self, file: &FileDiff, now: &OnDisk) -> Result<bool> {
        let Some(to) = &self.to else { return Ok(true) };
        Ok(match now {
            OnDisk::Nothing => file.is_deleted(),
            _ if file.is_deleted() => false,
            OnDisk::File(now, _) => is_same_text(now, &self.blob(to, file)?),
            OnDisk::Link(target) => target.as_os_str().as_encoded_bytes() == self.blob(to, file)?,
        })
    }

    /// Makes a file what it was at the start.
    fn restore(&self, file: &FileDiff, path: &Path, now: &OnDisk) -> Result<()> {
        let index = Index::empty()?;
        // A file that became a link is new too, but it was there before.
        let was_there = !file.is_new()
            || !self.repo.output(&["ls-tree", &self.base, "--", &file.path], None, Some(&index.file))?.is_empty();
        if was_there {
            let source = format!("--source={}", self.base);
            self.repo.output(&["restore", "--worktree", &source, "--", &file.path], None, Some(&index.file))?;
        } else if *now != OnDisk::Nothing {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    /// A file as a commit has it.
    fn blob(&self, commit: &str, file: &FileDiff) -> Result<Vec<u8>> {
        self.repo.output(&["cat-file", "blob", &format!("{commit}:{}", file.path)], None, None)
    }
}

/// An index that is not the user's, which goes with it.
struct Index {
    _folder: TempDir,
    file: PathBuf,
}

impl Index {
    fn empty() -> Result<Self> {
        let folder = tempfile::tempdir()?;
        Ok(Self { file: folder.path().join("index"), _folder: folder })
    }

    /// A copy of the user's.
    fn new(repo: &Repo) -> Result<Self> {
        let index = Self::empty()?;
        let (_, git) = crate::git_folder(&repo.root).context("this is no git repository")?;
        if let Ok(users) = fs::File::open(git.join("index")) {
            fs::copy(git.join("index"), &index.file)?;
            // Git looks into files that changed after their index was written, so the copy must not be newer.
            fs::File::options().write(true).open(&index.file)?.set_modified(users.metadata()?.modified()?)?;
        }
        Ok(index)
    }

    /// Has git see files that it does not track.
    fn show<'a>(&self, repo: &Repo, paths: impl Iterator<Item = &'a str>, ignored: bool) -> Result<()> {
        let paths: String = paths.flat_map(|path| [path, "\0"]).collect();
        if paths.is_empty() {
            return Ok(());
        }
        let mut arguments = vec!["add", "--intent-to-add", "--pathspec-from-file=-", "--pathspec-file-nul"];
        arguments.extend(ignored.then_some("--force"));
        repo.output(&arguments, Some(paths.as_bytes()), Some(&self.file)).map(drop)
    }
}

/// What is at a path.
#[derive(Clone, Debug, PartialEq, Eq)]
enum OnDisk {
    Nothing,
    /// A file, with its permissions.
    File(Vec<u8>, u32),
    Link(PathBuf),
}

impl OnDisk {
    fn read(path: &Path) -> Result<Self> {
        let data = match fs::symlink_metadata(path) {
            Ok(data) => data,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Self::Nothing),
            Err(error) => return Err(error.into()),
        };
        if data.is_symlink() {
            return Ok(Self::Link(fs::read_link(path)?));
        }
        ensure!(data.is_file(), "a folder is in its place");
        Ok(Self::File(fs::read(path)?, data.permissions().mode()))
    }

    fn write(&self, path: &Path) -> Result<()> {
        // Only a file is written over; anything else makes way.
        if !matches!(self, Self::File(..)) || !fs::symlink_metadata(path).is_ok_and(|data| data.is_file()) {
            let _ = fs::remove_file(path);
        }
        match self {
            Self::Nothing => {}
            Self::Link(target) => symlink(target, path)?,
            Self::File(bytes, mode) => {
                if let Some(folder) = path.parent() {
                    fs::create_dir_all(folder)?;
                }
                fs::write(path, bytes)?;
                fs::set_permissions(path, fs::Permissions::from_mode(*mode))?;
            }
        }
        Ok(())
    }
}

/// What came of reverting something in a file.
#[derive(Debug)]
pub struct Reverted {
    pub undo: Undo,
    /// How many of the file's changes were reverted; everything without a number.
    pub changes: Option<usize>,
    /// How many were not, since their lines changed since.
    pub left: usize,
}

/// A file as it was before something in it was reverted.
#[derive(Debug)]
pub struct Undo {
    pub path: PathBuf,
    was: OnDisk,
    is: OnDisk,
}

impl Undo {
    /// Puts back what was reverted, unless the file changed since.
    pub fn undo(&self) -> Result<()> {
        ensure!(OnDisk::read(&self.path)? == self.is, CHANGED);
        self.was.write(&self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::tests::repository;

    /// A commit of every file as it is, as Castro's checkpoints are: of no branch, with files git does not track.
    fn checkpoint(repo: &Repo) -> String {
        let index = Index::new(repo).unwrap();
        let git = |arguments: &[&str]| {
            String::from_utf8(repo.output(arguments, None, Some(&index.file)).unwrap()).unwrap().trim().to_owned()
        };
        git(&["add", "--all"]);
        let tree = git(&["write-tree"]);
        git(&["commit-tree", &tree, "-m", "checkpoint"])
    }

    struct Checkout {
        _folder: TempDir,
        repo: Repo,
    }

    impl Checkout {
        fn new() -> Self {
            let (folder, repo) = repository();
            repo.run(&["commit", "-q", "--allow-empty", "-m", "First"]).unwrap();
            Self { _folder: folder, repo }
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.repo.root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn text(&self, path: &str) -> Option<String> {
            fs::read_to_string(self.repo.root.join(path)).ok()
        }

        fn review(&self, base: &str, to: Option<&str>) -> (Review, Vec<FileDiff>) {
            let review = Review { repo: self.repo.clone(), base: base.into(), to: to.map(Into::into) };
            let files = parse_diff(&review.read().unwrap().diff);
            (review, files)
        }
    }

    fn file<'a>(files: &'a [FileDiff], path: &str) -> &'a FileDiff {
        files.iter().find(|file| file.path == path).unwrap_or_else(|| panic!("no {path} among {files:?}"))
    }

    #[test]
    fn a_review_shows_new_files_and_those_ignored_since_and_reverts_each() {
        let it = Checkout::new();
        it.write("kept.txt", "kept\n");
        it.write("gone.sh", "#!/bin/sh\n");
        fs::set_permissions(it.repo.root.join("gone.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        it.write("ignored.txt", "one\n");
        it.write("link", "a file\n");
        let base = checkpoint(&it.repo);
        let index = fs::read(it.repo.root.join(".git/index")).ok();
        fs::remove_file(it.repo.root.join("gone.sh")).unwrap();
        it.write("ignored.txt", "one\ntwo\n");
        it.write(".gitignore", "ignored.txt\n");
        it.write("a new b/we\"ird é.txt", "new\n");
        it.write("empty.txt", "");
        fs::remove_file(it.repo.root.join("link")).unwrap();
        symlink("kept.txt", it.repo.root.join("link")).unwrap();
        it.repo.run(&["init", "-q", "nested"]).unwrap();
        fs::File::create(it.repo.root.join("large.bin")).unwrap().set_len(LARGEST + 1).unwrap();

        let (review, files) = it.review(&base, None);
        let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
        let first = [".gitignore", "a new b/we\"ird é.txt", "empty.txt", "gone.sh", "ignored.txt"];
        assert_eq!(paths, [&first[..], &["link", "link"]].concat());
        assert_eq!(review.read().unwrap().left_out, [("large.bin".to_owned(), LARGEST + 1)]);
        assert_eq!(file(&files, "ignored.txt").changes(), [(0, 1..2)]);

        for path in &paths {
            let reverted = review.revert(file(&files, path), |_, _| true).unwrap();
            assert_eq!((reverted.changes, reverted.left), (None, 0));
        }
        assert_eq!(it.review(&base, None).1, []);
        assert_eq!((it.text("ignored.txt"), it.text("empty.txt")), (Some("one\n".into()), None));
        assert_eq!(it.text("link").as_deref(), Some("a file\n"));
        let mode = fs::metadata(it.repo.root.join("gone.sh")).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111);
        assert_eq!(fs::read(it.repo.root.join(".git/index")).ok(), index, "the user's index is left alone");
    }

    #[test]
    fn a_change_is_reverted_alone_and_brought_back() {
        let it = Checkout::new();
        it.write("a.txt", "1\n2\n3\n4\n5");
        let base = checkpoint(&it.repo);
        it.write("a.txt", "one\n2\n3\n4\nfive\nsix\n");
        let (review, files) = it.review(&base, None);
        let file = file(&files, "a.txt");
        assert_eq!(file.changes(), [(0, 0..2), (0, 5..8)]);

        let last = |hunk, line| (hunk, (5..8).contains(&line)) == (0, true);
        let reverted = review.revert(file, last).unwrap();
        assert_eq!((it.text("a.txt").unwrap().as_str(), reverted.changes), ("one\n2\n3\n4\n5", Some(1)));
        let stale = review.revert(file, last).unwrap_err();
        assert_eq!(stale.to_string(), CHANGED);
        reverted.undo.undo().unwrap();
        assert_eq!(it.text("a.txt").unwrap(), "one\n2\n3\n4\nfive\nsix\n");

        // Only the old last line, which had no end: the lines that stay must not run into it.
        review.revert(file, |_, line| line == 5).unwrap();
        assert_eq!(it.text("a.txt").unwrap(), "one\n2\n3\n4\n5\nfive\nsix\n");
        assert!(reverted.undo.undo().is_err(), "the file changed since");
    }

    #[test]
    fn reverting_keeps_line_endings_that_git_changes_for_its_copy() {
        let it = Checkout::new();
        it.write(".gitattributes", "* text=auto eol=crlf\n");
        it.write("a.cs", "1\r\n2\r\n3\r\n");
        let base = checkpoint(&it.repo);
        it.write("a.cs", "1\r\ntwo\r\n3\r\nfour\r\n");
        let to = checkpoint(&it.repo);
        let (review, files) = it.review(&base, None);
        let undo = review.revert(file(&files, "a.cs"), |_, line| line < 3).unwrap().undo;
        assert_eq!(it.text("a.cs").unwrap(), "1\r\n2\r\n3\r\nfour\r\n");
        undo.undo().unwrap();
        let (review, files) = it.review(&base, Some(&to));
        review.revert(file(&files, "a.cs"), |_, line| line < 3).unwrap();
        assert_eq!(it.text("a.cs").unwrap(), "1\r\n2\r\n3\r\nfour\r\n");
    }

    #[test]
    fn an_earlier_change_is_reverted_where_its_lines_are_still_as_it_left_them() {
        let it = Checkout::new();
        it.write("a.txt", "1\n2\n3\n4\n5\n6\n7\n8\n9\n");
        it.write("old.txt", "old\n");
        let base = checkpoint(&it.repo);
        it.write("a.txt", "one\n2\n3\n4\nfive\n6\n7\n8\n9\n");
        it.write("new.txt", "new\n");
        it.write("more.txt", "more\n");
        fs::remove_file(it.repo.root.join("old.txt")).unwrap();
        let to = checkpoint(&it.repo);
        it.write("a.txt", "zero\none\n2\n3\n4\nFIVE\n6\n7\n8\nnine\n");
        it.write("more.txt", "more\nand more\n");

        let (review, files) = it.review(&base, Some(&to));
        let whole = |path: &str| review.revert(file(&files, path), |_, _| true);
        let reverted = whole("a.txt").unwrap();
        assert_eq!(it.text("a.txt").unwrap(), "zero\n1\n2\n3\n4\nFIVE\n6\n7\n8\nnine\n");
        assert_eq!((reverted.changes, reverted.left), (Some(1), 1));
        assert_eq!(whole("a.txt").unwrap_err().to_string(), LINES_CHANGED);
        assert_eq!((whole("new.txt").unwrap().changes, it.text("new.txt")), (None, None));
        assert_eq!((whole("old.txt").unwrap().changes, it.text("old.txt")), (None, Some("old\n".into())));
        assert_eq!(whole("more.txt").unwrap_err().to_string(), CHANGED);
    }

    #[test]
    fn what_later_changes_put_beside_a_change_stays() {
        let it = Checkout::new();
        let reverted = |before: &str, after: &str, now: &str| {
            it.write("a.rs", before);
            let base = checkpoint(&it.repo);
            it.write("a.rs", after);
            let to = checkpoint(&it.repo);
            it.write("a.rs", now);
            let (review, files) = it.review(&base, Some(&to));
            review.revert(file(&files, "a.rs"), |_, _| true).map(|_| it.text("a.rs").unwrap()).ok()
        };
        let [a, b, c] = ["a", "b", "c"].map(|name| format!("fn {name}() {{\n    {name}\n}}\n"));
        assert_eq!(reverted(&c, &[&*a, &c].concat(), &[&*a, &b, &c].concat()), Some([&*b, &c].concat()));
        assert_eq!(reverted(&c, &[&*c, &a].concat(), &[&*c, &a, &b].concat()), Some([&*c, &b].concat()));
        // What was removed goes back between the lines it stood between, while they still stand together.
        assert_eq!(reverted("1\n2\n3\n", "1\n3\n", "0\n1\n3\n4\n").as_deref(), Some("0\n1\n2\n3\n4\n"));
        assert_eq!(reverted("1\n2\n3\n", "1\n3\n", "1\nx\n3\n"), None);
        assert_eq!(reverted("1\n2\n", "1\n", "1\n3\n"), None);
        assert_eq!(reverted("1\n2\n", "2\n", "2\n3\n").as_deref(), Some("1\n2\n3\n"));
        // Of two lines that read the same, the one that was changed goes back.
        assert_eq!(
            reverted("x\n1\ny\n0\nz\n", "x\n0\ny\n0\nz\n", "x\n0\ny\n0\nend\n").as_deref(),
            Some("x\n1\ny\n0\nend\n")
        );
    }

    #[test]
    fn a_review_of_a_branch_starts_where_this_one_left_it() {
        let it = Checkout::new();
        let left = it.repo.run(&["rev-parse", "HEAD"]).unwrap().trim().to_owned();
        it.repo.run(&["switch", "-q", "-c", "mine"]).unwrap();
        it.repo.run(&["commit", "-q", "--allow-empty", "-m", "Mine"]).unwrap();
        it.repo.run(&["switch", "-q", "main"]).unwrap();
        it.repo.run(&["commit", "-q", "--allow-empty", "-m", "Theirs"]).unwrap();
        it.repo.run(&["switch", "-q", "mine"]).unwrap();
        assert_eq!(it.repo.start_of("main").unwrap(), left);
        assert_eq!(it.repo.start_of("HEAD~1").unwrap(), left);
        assert_eq!(it.repo.start_of("nothing").unwrap_err().to_string(), "there is no commit nothing");
    }
}
