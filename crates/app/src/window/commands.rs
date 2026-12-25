//! Everything the user can do by name or by chord. A command is one line here: its action, its title in Find
//! and its chords. JetBrains' chords where an IDE has the command, a terminal's where terminals do.

use casterm_term::keys::{single, types};
/// The kit's own, so that they do in a terminal what they do in text and on web pages.
pub use gpui_kit::component::input::{Copy, Cut, Paste, Redo, Search as Find, SelectAll, Undo};
use gpui_kit::*;

use super::config::Config;

pub struct Command {
    /// Its name in `config.toml`.
    pub name: &'static str,
    pub title: &'static str,
    pub chords: &'static [&'static str],
    /// Where its chords count: everywhere without one.
    pub context: Option<&'static str>,
    pub action: fn() -> Box<dyn Action>,
}

/// Makes [`COMMANDS`] of the lines below, and an action for each but the kit's.
macro_rules! commands {
    (kits { $($kits:ident $kits_name:literal $kits_title:literal $kits_context:expr, $kits_chords:tt;)* }
     $($ours:ident $name:literal $title:literal $context:expr, $chords:tt;)*) => {
        actions!(casterm, [$($ours),*]);

        pub static COMMANDS: &[Command] = &[
            $(commands!($ours $name $title $context, $chords),)*
            $(commands!($kits $kits_name $kits_title $kits_context, $kits_chords),)*
        ];
    };
    ($action:ident $name:literal $title:literal $context:expr, [$($chord:literal),*]) => {
        Command {
            name: $name,
            title: $title,
            chords: &[$($chord),*],
            context: $context,
            action: || Box::new($action),
        }
    };
}

pub const TERMINAL: &str = "Terminal";
pub const EDITOR: &str = "CodeEditor";
pub const REVIEW: &str = "Review";
pub const PROPOSAL: &str = "Proposal";
/// What the user opened in the island, which has Tab for itself.
pub const ISLAND: &str = "Island";
pub const BROWSER: &str = "Browser";
/// Everywhere, but where the same chord does something with what the user is in.
const WINDOW: &str = "Workspace";
/// Every key without ⌘ is the program's in a terminal, but for Ctrl+Tab.
const BUT_TERMINAL: &str = "!Terminal";
/// Where the kit binds no editing keys, since nothing of its own is typed into there.
const NOT_THE_KITS: &str = "Terminal || Browser";
/// The editor, with the text in it, which has chords of its own.
const IN_EDITOR: &str = "CodeEditor || (CodeEditor > Input)";
/// Where there is code that is not the user's alone.
const CODE: &str = "CodeEditor || Diff";
/// The panes that show changes. A chord that counts everywhere wins over all but the innermost context, so what takes the
/// focus in them is named too.
const CHANGES: &str = "Review || (Review > Diff) || Proposal || (Proposal > Input)";

commands! {
    kits {
        Find "find" "Find in this pane" None, ["cmd-f"];
        Undo "undo" "Undo" Some(BROWSER), ["cmd-z"];
        Redo "redo" "Redo" Some(BROWSER), ["cmd-shift-z"];
        Cut "cut" "Cut" Some(BROWSER), ["cmd-x"];
        Copy "copy" "Copy" Some(NOT_THE_KITS), ["cmd-c"];
        Paste "paste" "Paste" Some(NOT_THE_KITS), ["cmd-v"];
        SelectAll "select-all" "Select all" Some(NOT_THE_KITS), ["cmd-a"];
    }

    FindAnything "palette" "Find anything" None, ["cmd-k", "cmd-shift-a"];
    GoToFile "go-to-file" "Go to file" None, ["cmd-p", "cmd-shift-o"];
    FindInFiles "find-in-files" "Find in files" None, ["cmd-shift-f"];
    Cast "cast" "Cast a pane: open anything beside this one" None, ["cmd-o"];

    NewWindow "new-window" "New window" None, ["cmd-n"];
    NewTerminal "new-terminal" "New terminal" None, ["cmd-t"];
    NewAgent "new-agent" "New agent" None, ["cmd-shift-n"];
    OpenFolder "open-folder" "New session, or open a folder as one" None, ["cmd-alt-o"];
    SplitRight "split-right" "Split right" None, ["cmd-d"];
    SplitDown "split-down" "Split down" None, ["cmd-shift-d"];
    ClosePane "close-pane" "Close pane" None, ["cmd-w"];
    CloseTab "close-tab" "Close tab" None, ["cmd-shift-w"];
    CloseWindow "close-window" "Close window, leaving everything running" None, [];
    ZoomPane "zoom-pane" "Zoom pane, or give it its size back" None, ["cmd-shift-enter"];
    BalancePanes "balance-panes" "Give every pane the same space" None, ["cmd-alt-="];
    PaneToTab "pane-to-tab" "Move pane to a tab of its own" None, [];
    FocusLeft "focus-left" "Go to the pane on the left" None, ["cmd-alt-left"];
    FocusRight "focus-right" "Go to the pane on the right" None, ["cmd-alt-right"];
    FocusUp "focus-up" "Go to the pane above" None, ["cmd-alt-up"];
    FocusDown "focus-down" "Go to the pane below" None, ["cmd-alt-down"];
    NextTab "next-tab" "Next tab" None, ["cmd-shift-]", "ctrl-tab"];
    PreviousTab "previous-tab" "Previous tab" None, ["cmd-shift-[", "ctrl-shift-tab"];
    NextSession "next-session" "Next session" None, ["cmd-alt-]"];
    PreviousSession "previous-session" "Previous session" None, ["cmd-alt-["];
    NextWaiting "next-waiting" "Go to the agent that waits for you" None, ["cmd-j"];
    Answer "answer" "Let the agent that asks go on" Some(WINDOW), ["cmd-enter"];
    RenameTab "rename-tab" "Rename tab" None, [];
    RenameSession "rename-session" "Rename session" None, [];
    CloseSession "close-session" "Close session" None, [];
    SeeAll "see-all" "See every session from above, or go back in" None, ["cmd-e"];
    ToggleSessions "toggle-sessions" "Show or hide the sessions" None, ["cmd-\\"];
    ToggleFiles "toggle-files" "Show or hide the files" None, ["cmd-shift-e"];
    MoveSessions "move-sessions" "Move the sessions to the other side" None, [];
    MoveFiles "move-files" "Move the files to the other side" None, [];

    OpenGit "open-git" "Open git" None, ["cmd-shift-g", "cmd-9"];
    OpenReview "open-review" "Review what changed since the last commit" None, [];
    OpenBoard "open-board" "Open board" None, ["cmd-shift-b"];
    OpenNotes "open-notes" "Open notes" None, ["cmd-shift-m"];
    OpenCanvas "open-canvas" "Open canvas" None, ["cmd-shift-y"];
    OpenBrowser "open-browser" "Open browser" None, ["cmd-shift-i"];
    OpenDebugger "open-debugger" "Open debugger" None, ["cmd-shift-u"];

    Run "run" "Run…" None, ["cmd-r"];
    DebugRun "debug-run" "Debug…" None, ["cmd-shift-r"];
    DebugContinue "debug-continue" "Continue" Some(BUT_TERMINAL), ["f9"];
    DebugOver "debug-over" "Step over" Some(BUT_TERMINAL), ["f8"];
    DebugInto "debug-into" "Step into" Some(BUT_TERMINAL), ["f7"];
    DebugOut "debug-out" "Step out" Some(BUT_TERMINAL), ["shift-f8"];
    DebugStop "debug-stop" "Stop debugging" None, ["cmd-f2"];

    BiggerText "bigger-text" "Bigger text" None, ["cmd-=", "cmd-+"];
    SmallerText "smaller-text" "Smaller text" None, ["cmd--"];
    ResetText "reset-text" "Text at its usual size" None, ["cmd-0"];
    ChooseTheme "choose-theme" "Choose theme" None, [];
    ToggleRemote "toggle-remote" "Remote control from your phone" None, [];
    Settings "settings" "Settings" None, ["cmd-,"];
    Quit "quit" "Quit, leaving everything running" None, ["cmd-q"];
    QuitAll "quit-all" "Quit, and end every program" None, ["cmd-alt-q"];
    Hide "hide" "Hide Casterm" None, ["cmd-h"];
    HideOthers "hide-others" "Hide other apps" None, ["cmd-alt-h"];
    ShowAll "show-all" "Show all apps" None, [];
    Minimize "minimize" "Minimize" None, ["cmd-m"];
    ZoomWindow "zoom-window" "Zoom window" None, [];

    Clear "clear" "Clear" Some(TERMINAL), ["cmd-shift-k"];
    PreviousPrompt "previous-prompt" "Previous prompt" Some(TERMINAL), ["cmd-up"];
    NextPrompt "next-prompt" "Next prompt" Some(TERMINAL), ["cmd-down"];

    Save "save" "Save" Some(IN_EDITOR), ["cmd-s"];
    GoToDefinition "go-to-definition" "Go to definition" Some(IN_EDITOR), ["cmd-b", "f12"];
    FindUsages "find-usages" "Find usages" Some(IN_EDITOR), ["alt-f7", "shift-f12"];
    GoToSymbol "go-to-symbol" "Go to symbol in this file" Some(IN_EDITOR), ["cmd-f12", "cmd-shift-l"];
    GoToLine "go-to-line" "Go to line" Some(IN_EDITOR), ["cmd-l"];
    RenameSymbol "rename-symbol" "Rename symbol" Some(IN_EDITOR), ["shift-f6"];
    Format "format" "Format" Some(IN_EDITOR), ["cmd-alt-l"];
    ToggleComment "toggle-comment" "Comment, or uncomment" Some(IN_EDITOR), ["cmd-/"];
    ToggleBreakpoint "toggle-breakpoint" "Set or remove a breakpoint" Some(IN_EDITOR), ["cmd-f8"];
    GoBack "go-back" "Back" Some(IN_EDITOR), ["cmd-["];
    GoForward "go-forward" "Forward" Some(IN_EDITOR), ["cmd-]"];
    NextProblem "next-problem" "Next problem" Some(IN_EDITOR), ["f2"];
    TogglePreview "toggle-preview" "Show Markdown as a document, or its text" Some(IN_EDITOR), ["cmd-shift-v"];
    SendToAgent "send-to-agent" "Send the selection to the agent" Some(CODE), ["cmd-enter"];

    NextChange "next-change" "Next change" Some(CHANGES), ["f7"];
    PreviousChange "previous-change" "Previous change" Some(CHANGES), ["shift-f7"];
    RevertLines "revert-lines" "Revert the selected lines" Some(REVIEW), ["cmd-alt-z"];
    UndoRevert "undo-revert" "Put back what you reverted last" Some(REVIEW), ["cmd-z"];
    AcceptEdit "accept-edit" "Accept the agent's edit" Some(PROPOSAL), ["cmd-enter"];
    RejectEdit "reject-edit" "Reject the agent's edit" Some(PROPOSAL), ["cmd-shift-backspace"];
}

/// Goes to a tab of the session, or to a session, by its place.
#[derive(Clone, PartialEq, serde::Deserialize, schemars::JsonSchema, Action)]
#[action(namespace = casterm, no_json)]
pub struct GoToTab(pub usize);

#[derive(Clone, PartialEq, serde::Deserialize, schemars::JsonSchema, Action)]
#[action(namespace = casterm, no_json)]
pub struct GoToSession(pub usize);

/// What the kit has keys do in the whole window: go to the next control or the one before, open a menu, and copy where
/// Ctrl does that. In a terminal its program gets them, and in the island the focus stays.
const KITS_KEYS: [&str; 4] = ["tab", "shift-tab", "shift-f10", "ctrl-c"];

/// The kit's own bindings, as it left them.
struct KitsBindings(Vec<KeyBinding>);

impl Global for KitsBindings {}

/// Binds every command's chords and then the user's, which win. It starts over each time, so a chord the user takes out
/// of the settings goes.
pub fn bind(config: &Config, cx: &mut App) {
    if !cx.has_global::<KitsBindings>() {
        let kits = cx.key_bindings().borrow().bindings().cloned().collect();
        cx.set_global(KitsBindings(kits));
    }
    let mut bindings = cx.global::<KitsBindings>().0.clone();
    for chord in KITS_KEYS {
        bindings.extend(bindings_of(chord, NoAction.boxed_clone(), Some("Terminal || Island"), cx));
    }
    for command in COMMANDS {
        for chord in command.chords {
            bindings.extend(bindings_of(chord, (command.action)(), command.context, cx));
        }
    }
    for place in 1..=8 {
        bindings.extend(bindings_of(&format!("cmd-{place}"), Box::new(GoToTab(place - 1)), None, cx));
        bindings.extend(bindings_of(&format!("cmd-alt-{place}"), Box::new(GoToSession(place - 1)), None, cx));
    }
    for (chord, name) in &config.keys {
        let command = COMMANDS.iter().find(|command| command.name == name);
        let action = command.map_or_else(|| NoAction {}.boxed_clone(), |command| (command.action)());
        bindings.extend(bindings_of(chord, action, command.and_then(|command| command.context), cx));
    }
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
}

/// A chord's bindings: as it is written, and as it is typed.
fn bindings_of(chord: &str, action: Box<dyn Action>, context: Option<&str>, cx: &App) -> Vec<KeyBinding> {
    let context = context.and_then(|context| KeyBindingContextPredicate::parse(context).ok()).map(std::rc::Rc::new);
    let chord = on_this_platform(chord);
    let typed = as_typed(&chord, cx);
    let bind = |chord: String| {
        KeyBinding::load(&chord, action.boxed_clone(), context.clone(), false, None, cx)
            .map_err(|error| eprintln!("the chord {chord} is not bound: {error}"))
            .ok()
    };
    std::iter::once(chord).chain(typed).filter_map(bind).collect()
}

/// A chord as the window has it from the keyboard, when that differs: Shift with a key that is no letter comes as what
/// they type, so Shift and `]` as `}`.
fn as_typed(chord: &str, cx: &App) -> Option<String> {
    let mut stroke = parse(chord, cx).filter(|stroke| stroke.modifiers.shift)?;
    let key = single(&stroke.key).filter(|key| !key.is_ascii_alphabetic())?;
    stroke.key = types(key)?.1.into();
    stroke.modifiers.shift = false;
    Some(stroke.unparse(cx.platform_info().os))
}

fn parse(chord: &str, cx: &App) -> Option<Keystroke> {
    Keystroke::parse_with_os(chord, cx.platform_info().os).ok()
}

/// Command is the Mac's; elsewhere Ctrl alone is the terminal's, so Ctrl+Shift takes Command's place.
fn on_this_platform(chord: &str) -> String {
    if cfg!(target_os = "macos") {
        return chord.to_owned();
    }
    match chord.strip_prefix("cmd-shift-") {
        Some(rest) => format!("ctrl-alt-shift-{rest}"),
        None => chord.replacen("cmd-", "ctrl-shift-", 1),
    }
}

/// The chord of the command an action is.
pub fn chord_of(action: &dyn Action, cx: &App) -> Option<Keystroke> {
    chord(COMMANDS.iter().find(|command| (command.action)().partial_eq(action))?, cx)
}

/// A command's chord: the user's own where they have one, or else its first that they gave to nothing else.
pub fn chord(command: &Command, cx: &App) -> Option<Keystroke> {
    let keys = &cx.global::<Config>().keys;
    let own = keys.iter().find(|(_, name)| *name == command.name).map(|(chord, _)| chord.as_str());
    let free = command.chords.iter().copied().find(|chord| !keys.contains_key(*chord));
    parse(&on_this_platform(own.or(free)?), cx)
}
