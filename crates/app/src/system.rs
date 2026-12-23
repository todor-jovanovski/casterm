//! What the window asks of the system it runs on.

use gpui_kit::App;

/// Shows a notification of the system's, for when the user is in another app.
pub fn notify(title: &str, body: &str, _: &App) {
    let (title, body) = (title.to_owned(), body.to_owned());
    std::thread::spawn(move || {
        let result = if cfg!(target_os = "macos") {
            // As arguments, so nothing in a title is read as a script.
            let script = "on run argv\ndisplay notification (item 2 of argv) with title (item 1 of argv)\nend run";
            std::process::Command::new("osascript").args(["-e", script, &title, &body]).output()
        } else {
            std::process::Command::new("notify-send").args(["--app-name=Casterm", &title, &body]).output()
        };
        if let Err(error) = result {
            eprintln!("the system shows no notification: {error}");
        }
    });
}
