//! The menu bar. A Mac app needs it for more than its menus: the system adds the emoji picker, dictation, full screen and
//! tiling to those it knows by name.
//!
//! It holds only commands that count everywhere, but for the editing ones. The system gives a key that nothing took to
//! the menu before it gives it to a web page, and a command that does not count there would keep it. It also takes ⌘F
//! for an item with ⇧⌘F, so an item has no Shift in its chord unless the chord without it counts everywhere too.

use gpui_kit::*;

use super::commands::*;

/// Shows the menus, with the chords the commands have now.
pub fn show(cx: &App) {
    let line = MenuItem::separator;
    cx.set_menus([
        Menu::new("Casterm").items([
            MenuItem::action("Settings…", Settings),
            line(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            line(),
            item(Hide),
            item(HideOthers),
            item(ShowAll),
            line(),
            MenuItem::action("Quit Casterm", Quit),
            item(QuitAll),
        ]),
        Menu::new("File").items([
            item(NewWindow),
            item(NewTerminal),
            item(OpenFolder),
            item(NewAgent),
            line(),
            item(ClosePane),
            item(CloseTab),
            item(CloseSession),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            line(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("View").items([
            item(FindAnything),
            item(SeeAll),
            item(ToggleSessions),
            item(ToggleFiles),
            line(),
            item(SplitRight),
            item(SplitDown),
            line(),
            item(BiggerText),
            item(SmallerText),
            item(ResetText),
            item(ChooseTheme),
        ]),
        Menu::new("Window").items([item(Minimize), item(ZoomWindow)]),
    ]);
}

/// A command as an item, by its title.
fn item(action: impl Action) -> MenuItem {
    let command = COMMANDS.iter().find(|command| (command.action)().partial_eq(&action));
    MenuItem::action(in_title_case(command.map_or(action.name(), |command| command.title)), action)
}

/// A title as menus write theirs, with a capital on every word but the small ones.
fn in_title_case(title: &str) -> String {
    let capital = |word: &str| {
        let mut letters = word.chars();
        letters.next().map(|first| first.to_uppercase().chain(letters).collect::<String>()).unwrap_or_default()
    };
    let small = ["a", "and", "as", "at", "for", "in", "or", "the", "to"];
    let words = title.split(' ').map(|word| if small.contains(&word) { word.to_owned() } else { capital(word) });
    words.collect::<Vec<_>>().join(" ")
}
