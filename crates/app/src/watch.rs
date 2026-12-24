//! Telling views when files change, whoever changes them, until the task they get is dropped. Changes that come within
//! a moment of each other are told as one.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{App, AppContext, Task};
use ignore::gitignore::Gitignore;
use notify::{EventKind, RecursiveMode, Watcher};

/// Watches a file, which may not be there yet.
pub fn file(path: &Path, settle: Duration, cx: &App, changed: impl FnMut(&mut App) + 'static) -> Task<()> {
    // A file that is replaced rather than written is only seen from its folder.
    let folder = whole(path.parent().unwrap_or(path));
    let file = folder.join(path.file_name().unwrap_or_default());
    watch(vec![(folder, RecursiveMode::NonRecursive)], move |path| path == file, settle, cx, changed)
}

/// Watches a folder and everything in it.
pub fn folder(path: &Path, settle: Duration, cx: &App, changed: impl FnMut(&mut App) + 'static) -> Task<()> {
    watch(vec![(whole(path), RecursiveMode::Recursive)], |_| true, settle, cx, changed)
}

/// Watches what is in some folders, but not in the folders in those.
pub fn listings<'a>(
    folders: impl Iterator<Item = &'a PathBuf>,
    settle: Duration,
    cx: &App,
    changed: impl FnMut(&mut App) + 'static,
) -> Task<()> {
    let folders = folders.filter(|folder| folder.is_dir());
    watch(folders.map(|path| (whole(path), RecursiveMode::NonRecursive)).collect(), |_| true, settle, cx, changed)
}

/// Watches a project for what git would notice: its files, but for those it ignores, and its branches and commits.
pub fn project(root: &Path, settle: Duration, cx: &App, changed: impl FnMut(&mut App) + 'static) -> Task<()> {
    let root = whole(root);
    let folders = casterm_git::watched_folders(&root);
    let folders = folders.iter().map(|path| (whole(path), RecursiveMode::Recursive)).collect();
    // Ignore files further down hide little, and what they would hide only costs a look.
    let (ignored, _) = Gitignore::new(root.join(".gitignore"));
    let concerns = move |path: &Path| match path.strip_prefix(&root) {
        Ok(inside) if !inside.starts_with(".git") => {
            !ignored.matched_path_or_any_parents(inside, path.is_dir()).is_ignore()
        }
        // Git's own lock files come and go with every command, reading ones too.
        _ => path.extension().is_none_or(|ending| ending != "lock"),
    };
    watch(folders, concerns, settle, cx, changed)
}

/// A path without links, as the system tells of its changes.
fn whole(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

fn watch(
    folders: Vec<(PathBuf, RecursiveMode)>,
    concerns: impl Fn(&Path) -> bool + Send + 'static,
    settle: Duration,
    cx: &App,
    mut changed: impl FnMut(&mut App) + 'static,
) -> Task<()> {
    let (send, changes) = flume::bounded(1);
    let watching = cx.background_spawn(async move {
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if let Ok(event) = event
                && !matches!(event.kind, EventKind::Access(_))
                && event.paths.iter().any(|path| concerns(path))
            {
                // One that waits already says it.
                let _ = send.try_send(());
            }
        })?;
        for (folder, mode) in folders {
            watcher.watch(&folder, mode)?;
        }
        notify::Result::Ok(watcher)
    });
    cx.spawn(async move |cx| {
        let _watcher = match watching.await {
            Ok(watcher) => watcher,
            Err(error) => return eprintln!("changes to files are not seen: {error}"),
        };
        while changes.recv_async().await.is_ok() {
            cx.background_executor().timer(settle).await;
            let _ = changes.try_recv();
            cx.update(|cx| changed(cx));
        }
    })
}
