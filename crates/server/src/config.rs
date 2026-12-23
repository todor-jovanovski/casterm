//! The daemon's part of `config.toml`; the window reads its own.

use std::path::PathBuf;

use casterm_lang::ServerRule;
use casterm_proto::paths;
use serde::Deserialize;

use crate::agents::Rule;

#[derive(Clone, Debug, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Config {
    pub shell: Option<PathBuf>,
    /// Lines each terminal keeps.
    pub scrollback: usize,
    /// The agent new agent tabs start.
    pub agent: String,
    pub agents: Vec<Rule>,
    /// Language servers, over the built-in ones.
    pub servers: Vec<ServerRule>,
    pub remote: Remote,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Remote {
    /// Whether phones and browsers can reach Casterm from its start on.
    pub on: bool,
    /// The address and port to listen on.
    pub bind: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        let agent = if on_path("castro") { "castro" } else { "claude" };
        Self {
            shell: None,
            scrollback: 10_000,
            agent: agent.into(),
            agents: Vec::new(),
            servers: Vec::new(),
            remote: Remote::default(),
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let Ok(text) = std::fs::read_to_string(paths::config()) else { return Self::default() };
        toml::from_str(&text).unwrap_or_else(|error| {
            eprintln!("config.toml is ignored: {error}");
            Self::default()
        })
    }

    pub fn shell(&self) -> PathBuf {
        self.shell
            .clone()
            .or_else(|| std::env::var_os("SHELL").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/bin/sh"))
    }
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|folder| folder.join(program).is_file()))
}
