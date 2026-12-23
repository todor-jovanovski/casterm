//! The programs that language servers, formatters and debug adapters are: finding them, and installing what is missing.

use std::path::{Path, PathBuf};

use casterm_proto::paths;
use serde::Deserialize;

/// A program Casterm uses where it is installed.
#[derive(Clone, Debug, Deserialize)]
pub struct Tool {
    pub name: String,
    /// The program and its arguments.
    pub command: Vec<String>,
    #[serde(default)]
    install: Option<String>,
}

impl Tool {
    /// Finds it for a file or a folder.
    pub fn find(&self, path: &Path) -> Option<PathBuf> {
        find(self.command.first()?, path)
    }

    /// The command that installs it, where there is one.
    pub fn install(&self) -> Option<String> {
        self.install.as_ref().map(|command| command.replace("$TOOLS", &installed().to_string_lossy()))
    }
}

/// Where Casterm installs the tools it is asked to.
fn installed() -> PathBuf {
    paths::home().join("tools")
}

/// Finds a program for a file or a folder: in its project, among Casterm's own tools, on the path, and then where other
/// editors put theirs.
pub fn find(program: &str, path: &Path) -> Option<PathBuf> {
    let home = paths::user_home();
    let own = installed();
    let project = around(path).flat_map(|folder| [folder.join("node_modules/.bin"), folder.join(".venv/bin")]);
    let mut folders: Vec<PathBuf> = project.chain([own.join("node_modules/.bin"), own.join("bin")]).collect();
    folders.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
    folders.extend(["go/bin", ".cargo/bin", ".dotnet/tools", ".local/bin"].map(|folder| home.join(folder)));
    for tool in std::fs::read_dir(home.join(".castro/tools")).into_iter().flatten().flatten() {
        folders.extend([tool.path(), tool.path().join("node_modules/.bin"), tool.path().join("bin")]);
    }
    folders.push(home.join(".local/share/nvim/mason/bin"));
    folders.into_iter().map(|folder| folder.join(program)).find(|path| path.is_file())
}

/// A path and the folders around it, up to the root of its repository. The home folder is nobody's project.
pub fn around(path: &Path) -> impl Iterator<Item = &Path> {
    let home = paths::user_home();
    let mut beyond = false;
    path.ancestors().take_while(move |folder| {
        let within = !beyond && *folder != home;
        beyond = beyond || folder.join(".git").exists();
        within
    })
}

/// The folder of the project a file is in: the nearest that holds the first of some markers, or else the second and so
/// on. Each names a file, or several as good as each other with `|` between them, as [`holds`] takes them.
pub fn root_with(file: &Path, markers: &[String]) -> Option<PathBuf> {
    let marked = |folder: &Path, marker: &str| marker.split('|').any(|marker| holds(folder, marker).is_some());
    markers.iter().find_map(|marker| around(file).find(|folder| marked(folder, marker))).map(Into::into)
}

/// The file in a folder that a marker names: the one of that name, or the first that ends as `*.ending` says.
pub fn holds(folder: &Path, marker: &str) -> Option<PathBuf> {
    let Some(ending) = marker.strip_prefix('*') else {
        return Some(folder.join(marker)).filter(|path| path.exists());
    };
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
    files.filter(|path| path.to_string_lossy().ends_with(ending)).min()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_is_the_nearest_folder_with_the_best_marker_inside_the_repository() {
        let folder = tempfile::tempdir().unwrap();
        let make = |path: &str| {
            let path = folder.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        };
        for path in ["Cargo.lock", "repo/.git/HEAD", "repo/crates/a/Cargo.toml", "repo/crates/a/src/main.rs"] {
            make(path);
        }
        let file = folder.path().join("repo/crates/a/src/main.rs");
        let root = |markers: &[&str]| {
            let markers: Vec<String> = markers.iter().map(|it| (*it).to_owned()).collect();
            root_with(&file, &markers).map(|root| root.strip_prefix(folder.path()).unwrap().display().to_string())
        };
        // The lock file outside the repository is another project's.
        assert_eq!(root(&["Cargo.lock", "Cargo.toml"]).as_deref(), Some("repo/crates/a"));
        make("repo/Cargo.lock");
        assert_eq!(root(&["Cargo.lock", "Cargo.toml"]).as_deref(), Some("repo"));
        assert_eq!(root(&["go.mod|*.toml"]).as_deref(), Some("repo/crates/a"));
        assert_eq!(root(&["go.mod"]), None);
    }
}
