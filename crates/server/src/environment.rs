//! The user's environment, for a daemon that was not started from a shell.

use std::process::{Command, Stdio};

/// An app opened from the Finder has none of the variables the user's shell sets, such as the path to their tools, so
/// they are read from the login shell once.
pub(crate) fn adopt() {
    if std::env::var_os("SHLVL").is_some() {
        return;
    }
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/zsh".into());
    // Marked, since a shell's files may print anything before.
    let read = Command::new(shell)
        .args(["-l", "-i", "-c", "printf CASTERM-ENV; env -0"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let Ok(output) = read else { return };
    let text = String::from_utf8_lossy(&output.stdout);
    let Some((_, variables)) = text.split_once("CASTERM-ENV") else { return };
    for (name, value) in variables.split('\0').filter_map(|variable| variable.split_once('=')) {
        if !["_", "SHLVL", "PWD", "OLDPWD"].contains(&name) {
            // SAFETY: called before the daemon starts any thread.
            unsafe { std::env::set_var(name, value) };
        }
    }
}
