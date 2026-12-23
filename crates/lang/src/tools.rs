//! Finding the programs that language servers and debug adapters are.

use std::path::{Path, PathBuf};

use casterm_proto::paths;

/// Where Casterm installs servers and adapters it is asked to.
pub fn installed() -> PathBuf {
    paths::home().join("tools")
}

/// Finds a program: in the project, among Casterm's own tools, on the path, and then where other editors put theirs.
pub fn find(program: &str, root: &Path) -> Option<PathBuf> {
    let home = paths::user_home();
    let own = installed();
    let mut folders =
        vec![root.join("node_modules/.bin"), root.join(".venv/bin"), own.join("node_modules/.bin"), own.join("bin")];
    folders.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
    folders.extend(["go/bin", ".cargo/bin", ".dotnet/tools", ".local/bin"].map(|folder| home.join(folder)));
    for tool in std::fs::read_dir(home.join(".castro/tools")).into_iter().flatten().flatten() {
        folders.extend([tool.path(), tool.path().join("node_modules/.bin"), tool.path().join("bin")]);
    }
    folders.push(home.join(".local/share/nvim/mason/bin"));
    folders.into_iter().map(|folder| folder.join(program)).find(|path| path.is_file())
}

/// The nearest folder from a file upward that holds one of some files, given as names or `*.ending`.
pub fn root_with(file: &Path, markers: &[String]) -> Option<PathBuf> {
    file.ancestors().skip(1).find(|folder| markers.iter().any(|marker| holds(folder, marker).is_some())).map(Into::into)
}

/// The file in a folder that a marker names.
pub fn holds(folder: &Path, marker: &str) -> Option<PathBuf> {
    let Some(ending) = marker.strip_prefix('*') else {
        return Some(folder.join(marker)).filter(|path| path.exists());
    };
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.to_string_lossy().ends_with(ending))
        .collect();
    found.sort();
    found.into_iter().next()
}
