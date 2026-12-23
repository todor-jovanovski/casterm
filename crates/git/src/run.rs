//! Running git in a checkout, and what a git pane does with it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    pub root: PathBuf,
}

impl Repo {
    pub fn at(path: &Path) -> Result<Self> {
        let root = crate::checkout(path).with_context(|| format!("{} is in no git repository", path.display()))?;
        Ok(Self { root })
    }

    pub fn run(&self, arguments: &[&str]) -> Result<String> {
        self.run_with(arguments, None)
    }

    pub(crate) fn run_with(&self, arguments: &[&str], input: Option<&str>) -> Result<String> {
        let mut child = Command::new("git")
            // Reading must not hold the lock an agent's own git is waiting for.
            .args(["--no-optional-locks", "-c", "core.quotePath=false", "-c", "color.ui=false"])
            .args(arguments)
            .current_dir(&self.root)
            .env("LC_ALL", "C.UTF-8")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", "true")
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("git does not start")?;
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin.write_all(input.as_bytes())?;
        }
        let output = child.wait_with_output()?;
        if !output.status.success() {
            let error = String::from_utf8_lossy(&output.stderr);
            let said = String::from_utf8_lossy(&output.stdout);
            let why = if error.trim().is_empty() { said.trim() } else { error.trim() };
            bail!("{why}");
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn with_paths(&self, arguments: &[&str], paths: &[&str]) -> Result<()> {
        let mut all = arguments.to_vec();
        all.push("--");
        all.extend(paths);
        self.run(&all).map(drop)
    }

    pub fn stage(&self, paths: &[&str]) -> Result<()> {
        self.with_paths(&["add", "--all"], paths)
    }

    pub fn unstage(&self, paths: &[&str]) -> Result<()> {
        if self.run(&["rev-parse", "--verify", "--quiet", "HEAD"]).is_err() {
            // Before the first commit there is nothing to restore the index from.
            return self.with_paths(&["rm", "--cached", "-r", "-q"], paths);
        }
        self.with_paths(&["restore", "--staged"], paths)
    }

    /// Takes files' unstaged changes back, and deletes files git does not know.
    pub fn discard(&self, tracked: &[&str], untracked: &[&str]) -> Result<()> {
        if !tracked.is_empty() {
            self.with_paths(&["restore"], tracked)?;
        }
        if !untracked.is_empty() {
            self.with_paths(&["clean", "-f", "-d", "-q"], untracked)?;
        }
        Ok(())
    }

    /// Applies a patch to the index, or to the files, or takes it back out of either.
    pub fn apply(&self, patch: &str, to_index: bool, reverse: bool) -> Result<()> {
        let mut arguments = vec!["apply", "--whitespace=nowarn", "--unidiff-zero"];
        if to_index {
            arguments.push("--cached");
        }
        if reverse {
            arguments.push("--reverse");
        }
        arguments.push("-");
        self.run_with(&arguments, Some(patch)).map(drop)
    }

    pub fn commit(&self, message: &str, amend: bool) -> Result<()> {
        let mut arguments = vec!["commit", "-q", "-F", "-"];
        if amend {
            arguments.push("--amend");
        }
        self.run_with(&arguments, Some(message)).map(drop)
    }

    pub fn last_message(&self) -> Result<String> {
        self.run(&["log", "-1", "--format=%B"]).map(|message| message.trim_end().to_owned())
    }

    pub fn diff(&self, path: &str, staged: bool) -> Result<String> {
        let mut arguments = vec!["diff", "--no-ext-diff"];
        if staged {
            arguments.push("--cached");
        }
        arguments.extend(["--", path]);
        self.run(&arguments)
    }

    /// The diff that adds a file git does not track yet.
    pub fn diff_untracked(&self, path: &str) -> Result<String> {
        let text = std::fs::read(self.root.join(path))?;
        if text.contains(&0) {
            return Ok(format!("diff --git a/{path} b/{path}\nBinary files /dev/null and b/{path} differ\n"));
        }
        let text = String::from_utf8_lossy(&text);
        let count = text.lines().count();
        let added: String = text.lines().map(|line| format!("+{line}\n")).collect();
        Ok(format!(
            "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{count} @@\n{added}"
        ))
    }

    /// A commit's diff, of one file or of all.
    pub fn commit_diff(&self, commit: &str, path: Option<&str>) -> Result<String> {
        let mut arguments = vec!["show", "--format=", "--no-ext-diff", "-m", "--first-parent", commit];
        arguments.extend(path.iter().flat_map(|path| ["--", path]));
        self.run(&arguments)
    }

    /// A file as a commit has it; `None` where the commit has no such file.
    pub fn file_at(&self, commit: &str, path: &Path) -> Option<String> {
        let path = path.strip_prefix(&self.root).unwrap_or(path);
        self.run(&["show", &format!("{commit}:./{}", path.display())]).ok()
    }

    pub fn stash(&self, message: &str) -> Result<()> {
        let mut arguments = vec!["stash", "push", "--include-untracked"];
        if !message.is_empty() {
            arguments.extend(["-m", message]);
        }
        self.run(&arguments).map(drop)
    }

    pub fn push(&self, force: bool) -> Result<()> {
        let branch = crate::branch(&self.root).context("no branch to push")?;
        let has_upstream = self.run(&["rev-parse", "--abbrev-ref", "@{upstream}"]).is_ok();
        let mut arguments = vec!["push"];
        if force {
            arguments.push("--force-with-lease");
        }
        if !has_upstream {
            arguments.extend(["--set-upstream", "origin", &branch]);
        }
        self.run(&arguments).map(drop)
    }
}
