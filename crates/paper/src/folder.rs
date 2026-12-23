//! Where a project's board, notes and canvas are.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use casterm_proto::paths;

/// A project's papers: in its own `.casterm` folder when it has one, as a team that shares its board would make, and
/// otherwise in the user's, so a repository never gets files nobody asked for. Worktrees share their repository's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    path: PathBuf,
}

impl Folder {
    pub fn of(cwd: &Path) -> Self {
        let root = casterm_git::main_checkout(cwd).unwrap_or_else(|| cwd.to_owned());
        let own = root.join(".casterm");
        // The user's own folder, when the project is their home.
        if own.is_dir() && own != paths::home() {
            return Self { path: own };
        }
        let name = root.file_name().map_or_else(|| "root".into(), |name| name.to_string_lossy().into_owned());
        let mut hasher = DefaultHasher::new();
        root.hash(&mut hasher);
        Self { path: paths::home().join("projects").join(format!("{name}-{:08x}", hasher.finish() as u32)) }
    }

    pub fn board(&self) -> PathBuf {
        self.path.join("board.md")
    }

    pub fn notes(&self) -> PathBuf {
        self.path.join("notes")
    }

    pub fn canvas(&self) -> PathBuf {
        self.path.join("canvas.excalidraw")
    }

    /// The folder for a project's run configurations and other settings.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Writes a file, making its folder first.
pub(crate) fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(path, text)
}
