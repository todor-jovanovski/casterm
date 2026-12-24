//! Notes: Markdown files in a folder.

use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};
use casterm_proto::paths;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub path: PathBuf,
    /// Its first heading, or its file's name.
    pub title: String,
    /// The start of its text, for a list.
    pub excerpt: String,
    pub changed: SystemTime,
}

/// The notes in a folder and its subfolders, the last changed first.
pub fn list(folder: &Path) -> Vec<Note> {
    let mut notes = Vec::new();
    collect(folder, &mut notes);
    notes.sort_by_key(|note| std::cmp::Reverse(note.changed));
    notes
}

fn collect(folder: &Path, notes: &mut Vec<Note>) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect(&path, notes);
        } else if path.extension().is_some_and(|extension| extension == "md") {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let changed = entry.metadata().and_then(|data| data.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            notes.push(note(path, &text, changed));
        }
    }
}

fn note(path: PathBuf, text: &str, changed: SystemTime) -> Note {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty() && *line != "---");
    let first = lines.next().unwrap_or_default();
    let (title, excerpt) = match first.strip_prefix('#') {
        Some(heading) => (heading.trim_start_matches('#').trim().to_owned(), lines.next().unwrap_or_default()),
        None => (path.file_stem().unwrap_or_default().to_string_lossy().into_owned(), first),
    };
    // Without the marks for what is bold, code or a link to another note.
    let excerpt = ["**", "`", "[[", "]]"].iter().fold(excerpt.to_owned(), |text, mark| text.replace(mark, ""));
    Note { path, title, excerpt: excerpt.chars().take(120).collect(), changed }
}

/// The file a note's name stands for, which is always one in the folder.
pub fn file(folder: &Path, name: &str) -> PathBuf {
    let name = name.trim().replace([':', '\\', '\0'], "-");
    let name = if name.ends_with(".md") { name } else { format!("{name}.md") };
    let inside = Path::new(&name).components().filter(|part| matches!(part, Component::Normal(_)));
    folder.join(inside.collect::<PathBuf>())
}

/// Makes a note with its name as its heading, and answers with its file; one that exists stays as it is.
pub fn create(folder: &Path, name: &str) -> Result<PathBuf> {
    let path = file(folder, name);
    if !path.exists() {
        let heading = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        paths::write(&path, format!("# {heading}\n\n")).with_context(|| format!("cannot write {}", path.display()))?;
    }
    Ok(path)
}

pub fn append(folder: &Path, name: &str, text: &str) -> Result<PathBuf> {
    let path = create(folder, name)?;
    let note = std::fs::read_to_string(&path)?;
    let gap = if note.trim().is_empty() { "" } else { "\n\n" };
    paths::write(&path, format!("{}{gap}{}\n", note.trim_end(), text.trim_end()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_leave_the_notes_folder() {
        let folder = Path::new("/notes");
        assert_eq!(file(folder, "../../etc/passwd"), Path::new("/notes/etc/passwd.md"));
        assert_eq!(file(folder, "a/....//....//b"), Path::new("/notes/a/..../..../b.md"));
        assert_eq!(file(folder, "ideas/New: one"), Path::new("/notes/ideas/New- one.md"));
    }
}
