//! What someone means by a word they ask to open: an address, a folder, a file with its line, or a board, notes or
//! canvas.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use casterm_paper::Folder;
use casterm_proto::request::{Kind, Open};
use casterm_proto::{PaneContent, paths};
use casterm_term::shell_words;
use percent_encoding::percent_decode_str;
use url::Url;

/// What a new pane shows.
pub(crate) fn content(open: &Open, cwd: &Path) -> Result<PaneContent> {
    let target = open.target.as_deref();
    let kind = match (open.kind, target) {
        (Some(kind), _) => kind,
        (None, Some(target)) if open.command.is_empty() => {
            ensure!(folder(target, cwd).is_none(), "a folder is in no pane; `casterm open {target}` shows it");
            kind_of(target, cwd)
        }
        _ => Kind::Terminal,
    };
    let path = target.map(|target| cwd.join(paths::expand(target)));
    let folder = Folder::of(cwd);
    Ok(match kind {
        Kind::Terminal => {
            PaneContent::Terminal { command: open.command.clone(), run: open.run.clone(), env: open.env.clone() }
        }
        Kind::Editor => PaneContent::Editor { path: path.context("an editor needs a file")? },
        Kind::Git => PaneContent::Git,
        Kind::Browser => PaneContent::Browser { url: address(target.unwrap_or("about:blank")) },
        Kind::Board => PaneContent::Board { path: path.unwrap_or_else(|| folder.board()) },
        Kind::Notes => PaneContent::Notes { path: path.unwrap_or_else(|| folder.notes()) },
        Kind::Canvas => PaneContent::Canvas { path: path.unwrap_or_else(|| folder.canvas()) },
        Kind::Debug => PaneContent::Debug,
        Kind::Review | Kind::Proposal => bail!("`casterm review` and `casterm propose` open these"),
    })
}

/// The title a pane starts with.
pub(crate) fn title(content: &PaneContent) -> String {
    let file = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    match content {
        PaneContent::Terminal { run: Some(run), .. } => run.clone(),
        PaneContent::Terminal { command, .. } if !command.is_empty() => shell_words(command),
        PaneContent::Editor { path } => file(path),
        PaneContent::Canvas { path } => file(&path.with_extension("")),
        PaneContent::Browser { url } => url.split("//").nth(1).unwrap_or(url).trim_end_matches('/').to_owned(),
        other => other.kind().name(),
    }
}

/// The word without the line it may name, and that line.
pub(crate) fn with_line(target: &str, cwd: &Path) -> (String, Option<u32>) {
    if let Some(link) = file_link(target) {
        return link;
    }
    // A file may have that very name.
    if is_address(target) || cwd.join(paths::expand(target)).exists() {
        return (target.to_owned(), None);
    }
    let mut parts = target.splitn(3, ':');
    let path = parts.next().unwrap_or(target);
    match parts.next().and_then(|line| line.parse().ok()) {
        Some(line) if path != "localhost" => (path.to_owned(), Some(line)),
        _ => (target.to_owned(), None),
    }
}

/// The file and line of a link programs print for files: `file:`, or Castro's `castro:`, with a `#L12` at its end.
fn file_link(target: &str) -> Option<(String, Option<u32>)> {
    // Whatever computer it names is this one.
    let link = Url::parse(target).ok().filter(|link| matches!(link.scheme(), "file" | "castro"))?;
    let line = link.fragment().and_then(|place| {
        let digits = place.trim_start_matches(['L', 'l']);
        digits.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
    });
    Some((percent_decode_str(link.path()).decode_utf8_lossy().into_owned(), line))
}

fn is_address(target: &str) -> bool {
    ["http://", "https://", "file://", "about:", "data:"].iter().any(|scheme| target.starts_with(scheme))
}

fn address(target: &str) -> String {
    if is_address(target) { target.to_owned() } else { format!("http://{target}") }
}

fn is_page(target: &str) -> bool {
    is_address(target) || target.starts_with("localhost:")
}

/// The folder a target is, if it is one.
pub(crate) fn folder(target: &str, cwd: &Path) -> Option<PathBuf> {
    if is_page(target) {
        None
    } else {
        cwd.join(paths::expand(target)).canonicalize().ok().filter(|path| path.is_dir())
    }
}

fn kind_of(target: &str, cwd: &Path) -> Kind {
    if is_page(target) {
        return Kind::Browser;
    }
    let path = cwd.join(paths::expand(target));
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("excalidraw") => Kind::Canvas,
        Some("md") if casterm_paper::board::is_board(&path) => Kind::Board,
        _ => Kind::Editor,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_opens_as_what_it_is() {
        let cwd = Path::new("/");
        assert_eq!(kind_of("https://a.io", cwd), Kind::Browser);
        assert_eq!(kind_of("localhost:5173", cwd), Kind::Browser);
        assert_eq!(kind_of("plan.excalidraw", cwd), Kind::Canvas);
        assert_eq!(kind_of("src/main.rs", cwd), Kind::Editor);
        assert!(folder("tmp", cwd).is_some_and(|folder| folder.ends_with("tmp")));
        assert!(folder("nowhere", cwd).is_none() && folder("https://a.io", cwd).is_none());
    }

    #[test]
    fn a_target_may_name_a_line() {
        let named = |target: &str| with_line(target, Path::new("/"));
        assert_eq!(named("src/main.rs:12:4"), ("src/main.rs".into(), Some(12)));
        assert_eq!(named("localhost:5173"), ("localhost:5173".into(), None));
        assert_eq!(named("castro:///a%20b/c.ts#L12C5"), ("/a b/c.ts".into(), Some(12)));
        assert_eq!(named("castro:/a/c.ts"), ("/a/c.ts".into(), None));
        assert_eq!(named("file://mac.local/a/b.rs"), ("/a/b.rs".into(), None));
        assert_eq!(named("https://a.io/x#L3"), ("https://a.io/x#L3".into(), None));
    }
}
