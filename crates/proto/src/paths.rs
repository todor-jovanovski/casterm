//! Where Casterm keeps its files: `~/.casterm`, or `CASTERM_HOME` for a second, separate Casterm.

use std::path::PathBuf;

/// The variables every pane's program gets, so an agent knows it runs in Casterm and which pane is its own.
pub const SOCKET_VAR: &str = "CASTERM_SOCKET";
pub const PANE_VAR: &str = "CASTERM_PANE";
pub const HOME_VAR: &str = "CASTERM_HOME";

pub fn user_home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

pub fn home() -> PathBuf {
    std::env::var_os(HOME_VAR).map(PathBuf::from).unwrap_or_else(|| user_home().join(".casterm"))
}

pub fn socket() -> PathBuf {
    std::env::var_os(SOCKET_VAR).map(PathBuf::from).unwrap_or_else(|| home().join("casterm.sock"))
}

pub fn config() -> PathBuf {
    home().join("config.toml")
}

pub fn state() -> PathBuf {
    home().join("state.json")
}

pub fn scrollback() -> PathBuf {
    home().join("scrollback")
}

pub fn log() -> PathBuf {
    home().join("casterm.log")
}

/// A path as people write it, with the home folder as `~`.
pub fn short(path: &std::path::Path) -> String {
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
