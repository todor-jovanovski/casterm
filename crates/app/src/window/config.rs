//! The window's part of `config.toml`; the daemon reads its own.

use std::collections::BTreeMap;

use casterm_proto::paths;
use serde::Deserialize;

use super::theme::Palette;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub window: Window,
    /// Key chords and the actions they run, over the built-in ones. An empty action frees a chord.
    pub keys: BTreeMap<String, String>,
    pub themes: Vec<Palette>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Window {
    pub appearance: Appearance,
    pub theme: String,
    pub light_theme: String,
    /// The font of terminals and code.
    pub font: String,
    pub font_size: f32,
    /// The size of everything else's text.
    pub interface_size: f32,
    /// A line's height, as a share of the font's size.
    pub line_height: f32,
    /// Whether Option types as Alt in terminals, rather than special characters.
    pub option_as_alt: bool,
    /// Whether links to websites open in Casterm's browser rather than the system's.
    pub open_links: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    Dark,
    Light,
    #[default]
    System,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            appearance: Appearance::Dark,
            theme: "dusk".into(),
            light_theme: "day".into(),
            font: "CommitMono".into(),
            font_size: 12.5,
            interface_size: 13.0,
            line_height: 1.6,
            option_as_alt: true,
            open_links: true,
        }
    }
}

impl Config {
    pub fn load() -> Result<Self, String> {
        match std::fs::read_to_string(paths::config()) {
            Ok(text) => toml::from_str(&text).map_err(|error| format!("config.toml: {error}")),
            Err(_) => Ok(Self::default()),
        }
    }
}

impl gpui_kit::Global for Config {}

/// What `config.toml` starts as when the user first opens it.
pub const TEMPLATE: &str = r##"# Casterm's settings. Everything here is optional; a change shows as soon as the file is saved.

# These and [remote] count once the daemon starts again, as with `casterm upgrade`, which ends no program:
# shell = "/bin/zsh"
# scrollback = 10000
# agent = "castro"               # what a new agent tab runs

[window]
# appearance = "dark"            # dark, light or system
# theme = "dusk"                 # the dark one; Choose theme, in Find anything (cmd-k), lists them all
# light-theme = "day"
# font = "CommitMono"
# font-size = 12.5
# interface-size = 13
# line-height = 1.6
# option-as-alt = true
# open-links = true              # websites open in Casterm's browser

# Chords and actions; Find anything (cmd-k) lists the actions and their chords.
[keys]
# "cmd-shift-g" = "open-git"

# [remote]
# on = false                     # reach Casterm from your phone from the start
"##;

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn each_setting_of_the_template_is_where_it_is_read_once_it_is_no_comment() {
        let is_setting = |line: &&str| line.starts_with('[') || line.contains(" = ");
        let lines = TEMPLATE.lines().map(|line| line.strip_prefix("# ").unwrap_or(line)).filter(is_setting);
        let settings = lines.collect::<Vec<_>>().join("\n");
        let table: toml::Table = toml::from_str(&settings).unwrap();
        let names: BTreeSet<_> = table.keys().map(String::as_str).collect();
        assert_eq!(names, BTreeSet::from(["shell", "scrollback", "agent", "window", "keys", "remote"]));
        assert_eq!(toml::from_str::<Config>(&settings).unwrap().keys.len(), 1);
    }
}
