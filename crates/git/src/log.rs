//! The history, its branches, tags and stashes.

use std::path::PathBuf;

use anyhow::Result;

use crate::{ChangeKind, Repo};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    /// When it was committed, in seconds since the epoch.
    pub time: i64,
    /// Branches and tags on it, as git decorates it.
    pub refs: Vec<String>,
    pub subject: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    /// The short name, with the remote's in front for a remote's branch.
    pub name: String,
    pub current: bool,
    pub upstream: Option<String>,
    /// How it stands to its upstream, as git writes it: `ahead 1, behind 2`.
    pub track: String,
    /// The worktree that has it checked out, when that is another one.
    pub worktree: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    pub name: String,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refs {
    pub branches: Vec<Branch>,
    pub remotes: Vec<Branch>,
    pub tags: Vec<String>,
    pub stashes: Vec<Stash>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitFile {
    pub path: String,
    pub kind: ChangeKind,
}

impl Repo {
    /// The newest commits of every branch, or of one, or only those that match a search.
    pub fn log(&self, limit: usize, of: Option<&str>, search: &str) -> Result<Vec<Commit>> {
        let limit = format!("-{limit}");
        let mut arguments = vec![
            "log",
            "--topo-order",
            &limit,
            "--decorate=short",
            "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%ct%x1f%D%x1f%s",
        ];
        let grep = format!("--grep={search}");
        if !search.is_empty() {
            arguments.extend(["--regexp-ignore-case", &grep]);
        }
        match of {
            Some(of) => arguments.push(of),
            None => arguments.extend(["--branches", "--remotes", "--tags", "HEAD"]),
        }
        arguments.push("--");
        if self.run(&["rev-parse", "--verify", "--quiet", "HEAD"]).is_err() {
            return Ok(Vec::new());
        }
        Ok(self.run(&arguments)?.lines().filter_map(commit).collect())
    }

    pub fn refs(&self) -> Result<Refs> {
        let format =
            "--format=%(refname)%1f%(HEAD)%1f%(upstream:short)%1f%(upstream:track,nobracket)%1f%(worktreepath)";
        let output =
            self.run(&["for-each-ref", "--sort=-committerdate", format, "refs/heads", "refs/remotes", "refs/tags"])?;
        let mut refs = Refs::default();
        for line in output.lines() {
            let mut fields = line.split('\u{1f}');
            let (Some(name), Some(head)) = (fields.next(), fields.next()) else { continue };
            let mut field = || fields.next().filter(|field| !field.is_empty()).map(str::to_owned);
            let (upstream, track, worktree) = (field(), field().unwrap_or_default(), field().map(PathBuf::from));
            let worktree = worktree.filter(|worktree| *worktree != self.root);
            let branch = |name: &str| Branch { name: name.into(), current: head == "*", upstream, track, worktree };
            if let Some(name) = name.strip_prefix("refs/heads/") {
                refs.branches.push(branch(name));
            } else if let Some(name) = name.strip_prefix("refs/remotes/") {
                if !name.ends_with("/HEAD") {
                    refs.remotes.push(branch(name));
                }
            } else if let Some(name) = name.strip_prefix("refs/tags/") {
                refs.tags.push(name.into());
            }
        }
        let stashes = self.run(&["stash", "list", "--format=%gd%x1f%s"])?;
        refs.stashes = stashes
            .lines()
            .filter_map(|line| line.split_once('\u{1f}'))
            .map(|(name, message)| Stash { name: name.into(), message: message.into() })
            .collect();
        Ok(refs)
    }

    /// A commit's whole message.
    pub fn message(&self, commit: &str) -> Result<String> {
        self.run(&["log", "-1", "--format=%B", commit]).map(|message| message.trim_end().to_owned())
    }

    pub fn commit_files(&self, commit: &str) -> Result<Vec<CommitFile>> {
        let output = self.run(&["show", "--format=", "--name-status", "-z", "-m", "--first-parent", commit])?;
        let mut fields = output.split('\0').filter(|field| !field.is_empty());
        let mut files = Vec::new();
        while let Some(status) = fields.next() {
            let Some(kind) = status.trim_start().chars().next().and_then(ChangeKind::of) else { continue };
            let mut path = fields.next();
            if kind == ChangeKind::Renamed {
                path = fields.next();
            }
            files.extend(path.map(|path| CommitFile { path: path.into(), kind }));
        }
        Ok(files)
    }
}

fn commit(line: &str) -> Option<Commit> {
    let mut fields = line.splitn(7, '\u{1f}');
    let mut field = || fields.next();
    Some(Commit {
        hash: field()?.into(),
        parents: field()?.split_whitespace().map(Into::into).collect(),
        author: field()?.into(),
        email: field()?.into(),
        time: field()?.parse().ok()?,
        refs: field()?.split(", ").filter(|name| !name.is_empty()).map(Into::into).collect(),
        subject: field()?.into(),
    })
}
