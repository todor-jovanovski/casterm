//! Seeing which files of a project change on disk, for its language servers. Some look themselves and lose nothing by
//! hearing it twice; others, such as those of Python and Go, only know what their client tells them.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use notify::event::ModifyKind;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc::unbounded_channel;

/// Changes that come together are told together.
const SETTLE: Duration = Duration::from_millis(100);

/// How a file changed, by LSP's numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Created = 1,
    Changed = 2,
    Deleted = 3,
}

/// Watches a folder, until what it returns is dropped, for files that `concerns` picks and folders that are renamed.
pub fn watch(
    folder: &Path,
    concerns: impl Fn(&Path) -> bool + Send + 'static,
    tell: impl Fn(Vec<(PathBuf, Change)>) + Send + 'static,
) -> notify::Result<RecommendedWatcher> {
    let (send, mut changes) = unbounded_channel();
    // The system tells of changes by paths without links, and the servers know the folder as it was opened.
    let (known, real) = (folder.to_owned(), folder.canonicalize()?);
    let within = real.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        let renamed = matches!(event.kind, EventKind::Modify(ModifyKind::Name(_)));
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        for path in event.paths {
            if concerns(&path) || renamed && is_folder(&path) {
                let new = renamed || matches!(event.kind, EventKind::Create(_));
                let path = path.strip_prefix(&within).map_or(path.clone(), |inside| known.join(inside));
                let _ = send.send((path, new));
            }
        }
    })?;
    watcher.watch(&real, RecursiveMode::Recursive)?;
    tokio::spawn(async move {
        while let Some((path, new)) = changes.recv().await {
            tokio::time::sleep(SETTLE).await;
            let mut together = BTreeMap::from([(path, new)]);
            while let Ok((path, new)) = changes.try_recv() {
                *together.entry(path).or_default() |= new;
            }
            let how = |path: &Path, new| match (path.exists(), new) {
                (false, _) => Change::Deleted,
                (true, true) => Change::Created,
                (true, false) => Change::Changed,
            };
            tell(together.into_iter().map(|(path, new)| (path.clone(), how(&path, new))).collect());
        }
    });
    Ok(watcher)
}

/// Whether a path is a folder, or was one that is gone, but for git's own.
fn is_folder(path: &Path) -> bool {
    let of_git = path.components().any(|part| part == Component::Normal(".git".as_ref()));
    !of_git && (path.is_dir() || !path.exists() && path.extension().is_none())
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc::unbounded_channel;

    use super::*;

    #[tokio::test]
    async fn changes_come_by_the_path_the_folder_was_opened_with() {
        let folder = tempfile::tempdir().unwrap();
        let (real, link) = (folder.path().join("real"), folder.path().join("link"));
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("old.py"), "").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        // The system may still tell of what was done just before.
        tokio::time::sleep(SETTLE * 5).await;
        let (send, mut told) = unbounded_channel();
        let python = |path: &Path| path.extension().is_some_and(|ending| ending == "py");
        let _watcher = watch(&link, python, move |changes| drop(send.send(changes))).unwrap();
        tokio::time::sleep(SETTLE).await;
        std::fs::write(real.join("new.py"), "x = 1").unwrap();
        std::fs::write(real.join("new.txt"), "x").unwrap();
        std::fs::remove_file(real.join("old.py")).unwrap();
        let mut seen = BTreeMap::new();
        while seen.len() < 2 {
            let changes = tokio::time::timeout(Duration::from_secs(10), told.recv()).await.unwrap().unwrap();
            seen.extend(changes.into_iter().map(|(path, change)| (path, change as u8)));
        }
        let expected = [(link.join("new.py"), Change::Created as u8), (link.join("old.py"), Change::Deleted as u8)];
        assert_eq!(seen, BTreeMap::from(expected));
    }
}
