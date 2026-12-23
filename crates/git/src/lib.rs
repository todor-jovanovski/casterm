//! The git client behind Casterm's git panes.
//!
//! It runs the user's own git, so hooks, signing, credentials and configuration work as they do in a shell, and only
//! reads files itself where that saves a process on every prompt.

mod diff;
mod graph;
mod log;
mod review;
mod run;
mod status;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

pub use diff::{DiffLine, FileDiff, Hunk, Origin, parse_diff};
pub use graph::{GraphRow, Link, graph};
pub use log::{Branch, Commit, Refs, Stash};
pub use review::{Changed, Reverted, Review, Undo};
pub use run::Repo;
pub use status::{Change, ChangeKind, Operation, Status};

/// A checkout's git folder, following the file a worktree has in its place.
fn git_folder(path: &Path) -> Option<(PathBuf, PathBuf)> {
    path.ancestors().find_map(|root| {
        let git = root.join(".git");
        if git.is_dir() {
            return Some((root.to_owned(), git));
        }
        let text = fs::read_to_string(&git).ok()?;
        let folder = text.strip_prefix("gitdir:")?.trim();
        Some((root.to_owned(), root.join(folder)))
    })
}

/// The top folder of the checkout a path is in.
pub fn checkout(path: &Path) -> Option<PathBuf> {
    git_folder(path).map(|(root, _)| root)
}

/// The folder all of a repository's worktrees share.
fn shared_folder(git: &Path) -> Option<PathBuf> {
    match fs::read_to_string(git.join("commondir")) {
        Ok(shared) => git.join(shared.trim()).canonicalize().ok(),
        Err(_) => Some(git.to_owned()),
    }
}

/// The repository's main checkout, which all of its worktrees share.
pub fn main_checkout(path: &Path) -> Option<PathBuf> {
    let (_, git) = git_folder(path)?;
    shared_folder(&git)?.parent().map(Path::to_owned)
}

/// Where a change says something about a checkout: its files, and git's folders, which a worktree has elsewhere.
pub fn watched_folders(path: &Path) -> Vec<PathBuf> {
    let Some((root, git)) = git_folder(path) else { return vec![path.to_owned()] };
    let mut folders = vec![root];
    for folder in shared_folder(&git).into_iter().chain([git]) {
        if !folders.iter().any(|watched| folder.starts_with(watched)) {
            folders.push(folder);
        }
    }
    folders
}

/// The branch a checkout is on, or the start of its commit when it is on none.
pub fn branch(path: &Path) -> Option<String> {
    let (_, git) = git_folder(path)?;
    let head = fs::read_to_string(git.join("HEAD")).ok()?;
    let head = head.trim();
    Some(match head.strip_prefix("ref: refs/heads/") {
        Some(branch) => branch.to_owned(),
        None => head.chars().take(8).collect(),
    })
}

/// Makes a worktree for a branch beside the repository's main checkout, creating the branch when there is none.
pub fn add_worktree(from: &Path, branch: &str) -> Result<PathBuf> {
    let main = main_checkout(from).with_context(|| format!("{} is in no git repository", from.display()))?;
    let name = main.file_name().unwrap_or_default().to_string_lossy();
    let folder = main.with_file_name(format!("{name}-worktrees")).join(branch.replace('/', "-"));
    if folder.exists() {
        bail!("{} exists already", folder.display());
    }
    let repo = Repo::at(from)?;
    let target = folder.to_string_lossy();
    if repo.run(&["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok() {
        repo.run(&["worktree", "add", &target, branch])?;
    } else {
        repo.run(&["worktree", "add", "-b", branch, &target])?;
    }
    Ok(folder)
}
