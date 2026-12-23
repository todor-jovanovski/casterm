//! Where a project's board, notes and canvas are.

use std::os::unix::ffi::OsStrExt;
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
        // However a path is written, as by a link to it, it is the same project.
        let root = root.canonicalize().unwrap_or(root);
        let own = root.join(".casterm");
        // The user's own folder, when the project is their home.
        if own.is_dir() && own != paths::home() {
            return Self { path: own };
        }
        let name = root.file_name().map_or_else(|| "root".into(), |name| name.to_string_lossy().into_owned());
        Self { path: paths::home().join("projects").join(format!("{name}-{:08x}", mark(&root))) }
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

/// Tells projects with the same name apart by their paths (FNV-1a). Rust's own hashes may change with its versions, and
/// then a project's papers would not be found any more.
fn mark(root: &Path) -> u32 {
    let bytes = root.as_os_str().as_bytes();
    bytes.iter().fold(0x811c_9dc5, |hash: u32, byte| (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_is_the_same_by_every_path_to_it() {
        let folder = tempfile::tempdir().unwrap();
        let (project, link) = (folder.path().join("project"), folder.path().join("link"));
        std::fs::create_dir(&project).unwrap();
        std::os::unix::fs::symlink(&project, &link).unwrap();
        assert_eq!(Folder::of(&project), Folder::of(&link));
    }

    #[test]
    fn a_projects_folder_never_changes_its_name() {
        assert_eq!(mark(Path::new("/Users/me/projects/casterm")), 0xc043_ae68);
    }
}
