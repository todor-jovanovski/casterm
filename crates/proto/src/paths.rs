//! Where Casterm keeps its files, `~/.casterm`, or `CASTERM_HOME` for a second, separate Casterm, and how it writes them.

use std::path::{Path, PathBuf};
use std::{fs, io};

/// The variables every pane's program gets, so an agent knows it runs in Casterm, which pane is its own and where to
/// ask. Casterm itself only goes by its home, so a second one started from a pane of the first stays apart.
pub const SOCKET_VAR: &str = "CASTERM_SOCKET";
pub const PANE_VAR: &str = "CASTERM_PANE";

pub fn user_home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// Whether a folder may be a project's. One that has the user's home in it, or is that, is none: it holds all there is,
/// and the system asks the user before it lets anyone look into some of that. So nobody goes through it, and only what
/// lies right in it is looked at.
pub fn is_project(folder: &Path) -> bool {
    !user_home().starts_with(folder)
}

pub fn home() -> PathBuf {
    std::env::var_os("CASTERM_HOME").map(PathBuf::from).unwrap_or_else(|| user_home().join(".casterm"))
}

pub fn socket() -> PathBuf {
    home().join("casterm.sock")
}

pub fn config() -> PathBuf {
    home().join("config.toml")
}

pub fn state() -> PathBuf {
    home().join("state.json")
}

/// The app's windows, as they come back.
pub fn windows() -> PathBuf {
    home().join("windows.json")
}

pub fn scrollback() -> PathBuf {
    home().join("scrollback")
}

pub fn log() -> PathBuf {
    home().join("casterm.log")
}

/// Replaces a file as one step, making its folder first, so that nothing ever reads half of it.
pub fn write(path: &Path, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    // A link stays one, and what it points at is what changes.
    let path = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.new", std::process::id()));
    let new = path.with_file_name(name);
    fs::write(&new, bytes)?;
    if let Ok(old) = fs::metadata(&path) {
        fs::set_permissions(&new, old.permissions())?;
    }
    fs::rename(new, path)
}

/// A path as people write it, with the home folder as `~`.
pub fn short(path: &Path) -> String {
    match path.strip_prefix(user_home()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// The reverse of [`short`], for paths people type.
pub fn expand(path: &str) -> PathBuf {
    match path.strip_prefix('~') {
        Some("") => user_home(),
        Some(rest) if rest.starts_with('/') => user_home().join(&rest[1..]),
        _ => PathBuf::from(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_holds_everything_is_no_project() {
        let home = user_home();
        assert!(![&home, home.parent().unwrap(), Path::new("/")].into_iter().any(is_project));
        assert!(is_project(&home.join("projects")) && is_project(Path::new("/elsewhere")));
    }
}
