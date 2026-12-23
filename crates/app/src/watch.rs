//! Telling views when files change, whoever changes them.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::{App, Task};
use notify::{EventKind, RecursiveMode, Watcher};

/// Watches files, and folders with everything in them, until the task is dropped. Changes that come within `settle`
/// of each other are told together.
pub fn watch(
    paths: Vec<PathBuf>,
    settle: Duration,
    cx: &App,
    mut changed: impl FnMut(&HashSet<PathBuf>, &mut App) + 'static,
) -> Task<()> {
    let (send, received) = flume::unbounded();
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event
            && !matches!(event.kind, EventKind::Access(_))
        {
            let _ = send.send(event.paths);
        }
    });
    cx.spawn(async move |cx| {
        let Ok(mut watcher) = watcher else { return };
        for path in &paths {
            let mode = if path.is_dir() { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive };
            // A file that is replaced rather than written is only seen from its folder.
            let place = if path.is_dir() { path.as_path() } else { path.parent().unwrap_or(path) };
            let _ = watcher.watch(place, mode);
        }
        while let Ok(first) = received.recv_async().await {
            cx.background_executor().timer(settle).await;
            let all: HashSet<PathBuf> = first.into_iter().chain(received.try_iter().flatten()).collect();
            cx.update(|cx| changed(&all, cx));
        }
    })
}
