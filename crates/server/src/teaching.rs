//! How agents learn of Casterm's tools without anyone setting them up.
//!
//! Claude Code loads plugins from the folders a variable names, so each one in a pane has Casterm's MCP server, whatever
//! account it runs as, and none elsewhere does. Others read the skill that `casterm skill --install` puts where agents
//! share theirs.

use std::path::PathBuf;

use casterm_proto::paths;
use serde_json::json;

const PLUGINS: &str = "CLAUDE_CODE_PLUGIN_DIRS";
const PLUGIN: &str = "agents/claude";

/// Writes the plugin, which starts the server of the version that runs.
pub(crate) fn prepare() -> std::io::Result<()> {
    let server = std::env::current_exe()?;
    let plugin = json!({
        "name": "casterm",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "The tools of Casterm, the terminal this runs in: browser, debugger, runs, terminals and more",
        "mcpServers": { "casterm": { "command": server, "args": ["mcp"] } },
    });
    paths::write(&paths::home().join(PLUGIN).join(".claude-plugin/plugin.json"), format!("{plugin:#}\n"))
}

/// The variable that names the plugin, beside those the user has.
pub(crate) fn plugins() -> (&'static str, std::ffi::OsString) {
    let theirs = std::env::var_os(PLUGINS).unwrap_or_default();
    // A daemon that was started in a pane has that Casterm's.
    let is_theirs = |folder: &PathBuf| !folder.as_os_str().is_empty() && !folder.ends_with(PLUGIN);
    let theirs = std::env::split_paths(&theirs).filter(is_theirs);
    let all: Vec<PathBuf> = theirs.chain([paths::home().join(PLUGIN)]).collect();
    (PLUGINS, std::env::join_paths(all).unwrap_or_default())
}
