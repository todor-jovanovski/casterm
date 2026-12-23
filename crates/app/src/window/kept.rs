//! What is kept of the windows for the next time the app opens, in `windows.json`: the tabs of each, and where it was.

use std::path::Path;

use casterm_proto::{TabId, paths};
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use super::windows::Place;

/// A window as it comes back.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub tabs: Vec<TabId>,
    pub place: Option<Place>,
    /// Whether the sidebar is there, which it is not at first.
    #[serde(default)]
    pub shows_sidebar: bool,
    pub frame: Option<Frame>,
}

/// Where a window is on the screens.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    /// On its display, whose top left is at zero.
    #[serde(with = "KeptBounds")]
    bounds: WindowBounds,
    /// The display's own id, which stays the same when it is connected again.
    display: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "WindowBounds")]
enum KeptBounds {
    Windowed(Bounds<Pixels>),
    Maximized(Bounds<Pixels>),
    Fullscreen(Bounds<Pixels>),
}

impl Frame {
    pub fn of(window: &Window, cx: &App) -> Self {
        let display = window.display(cx).and_then(|display| display.uuid().ok());
        Self { bounds: window.window_bounds(), display: display.map(|id| id.to_string()) }
    }

    /// Where the window opens again: where it was, or in the middle of the main display when its own is gone or its
    /// title bar would be out of reach.
    pub fn find(&self, cx: &App) -> (Option<DisplayId>, WindowBounds) {
        let is_own = |display: &DisplayId| {
            let id = cx.find_display(*display).and_then(|display| display.uuid().ok());
            id.map(|id| id.to_string()) == self.display
        };
        let was = self.bounds.get_bounds();
        let title = point(was.center().x, was.origin.y);
        let displays = cx.displays();
        let own = displays.iter().find(|display| is_own(&display.id()));
        match own.filter(|display| display.bounds().contains(&title)) {
            Some(display) => (Some(display.id()), self.bounds),
            None => (None, WindowBounds::centered(None, was.size, cx)),
        }
    }
}

/// The windows there were when the app quit, the one the user was in last at the end.
pub fn read(file: &Path) -> Vec<Kept> {
    let Ok(kept) = std::fs::read(file) else { return Vec::new() };
    serde_json::from_slice(&kept).unwrap_or_else(|error| {
        eprintln!("the windows cannot come back as they were: {error}");
        Vec::new()
    })
}

pub fn write(file: &Path, windows: &[Kept]) {
    let written = serde_json::to_vec_pretty(windows).map_err(Into::into).and_then(|kept| paths::write(file, kept));
    if let Err(error) = written {
        eprintln!("the windows are not kept: {error}");
    }
}
