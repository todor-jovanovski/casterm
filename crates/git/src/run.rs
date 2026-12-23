//! Running git in a checkout, and what a git pane does with it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    pub root: PathBuf,
}

/// What the user may have set that would change how git's output reads.
const SETTINGS: [&str; 7] = [
    "core.quotePath=false",
    "color.ui=false",
    "color.diff=false",
    "diff.noprefix=false",
    "diff.mnemonicPrefix=false",
    "diff.srcPrefix=a/",
    "diff.dstPrefix=b/",
];

impl Repo {
    pub fn at(path: &Path) -> Result<Self> {
        let root = crate::checkout(path).with_context(|| format!("{} is in no git repository", path.display()))?;
        Ok(Self { root })
    }

    pub fn run(&self, arguments: &[&str]) -> Result<String> {
        self.run_with(arguments, None)
    }

    fn run_with(&self, arguments: &[&str], input: Option<&str>) -> Result<String> {
        let output = self.output(arguments, input.map(str::as_bytes), None)?;
        Ok(String::from_utf8_lossy(&output).into_owned())
    }

    /// Runs git and gives what it printed, byte for byte. With an index of its own, it leaves the user's alone and takes
    /// paths as they are, without wildcards.
    pub(crate) fn output(&self, arguments: &[&str], input: Option<&[u8]>, index: Option<&Path>) -> Result<Vec<u8>> {
        let mut git = Command::new("git");
        // Reading must not hold the lock an agent's own git is waiting for.
        git.arg("--no-optional-locks");
        for setting in SETTINGS {
            git.args(["-c", setting]);
        }
        // A git hook that starts Casterm hands these on.
        for of_another in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"] {
            git.env_remove(of_another);
        }
        if let Some(index) = index {
            git.env("GIT_INDEX_FILE", index).env("GIT_LITERAL_PATHSPECS", "1");
        }
        let mut child = git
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
            stdin.write_all(input)?;
        }
        let output = child.wait_with_output()?;
        if !output.status.success() {
            let error = String::from_utf8_lossy(&output.stderr);
            let said = String::from_utf8_lossy(&output.stdout);
            let why = if error.trim().is_empty() { said.trim() } else { error.trim() };
            bail!("{why}");
        }
        Ok(output.stdout)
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
        let head = format!("diff --git a/{path} b/{path}\nnew file mode 100644\n");
        let text = std::fs::read(self.root.join(path))?;
        if text.is_empty() {
            return Ok(head);
        }
        if text.contains(&0) {
            return Ok(format!("{head}Binary files /dev/null and b/{path} differ\n"));
        }
        let text = String::from_utf8_lossy(&text);
        let added: String = text.lines().map(|line| format!("+{line}\n")).collect();
        Ok(format!("{head}--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{} @@\n{added}", text.lines().count()))
    }

    /// What a commit changed from its first parent.
    pub fn commit_diff(&self, commit: &str) -> Result<String> {
        self.run(&["show", "--format=", "--no-ext-diff", "-m", "--first-parent", commit])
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
