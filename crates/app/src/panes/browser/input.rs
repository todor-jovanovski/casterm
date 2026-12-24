//! The mouse and the keyboard of an agent, given to the page itself. The page takes them for the user's, so what only a
//! user may start does start, and neither their pointer nor their keyboard goes anywhere.

use objc2::rc::Retained;
use objc2::{msg_send, sel};
use objc2_app_kit::{NSEvent, NSEventModifierFlags as Flags, NSEventType};
use objc2_foundation::{NSObjectProtocol as _, NSPoint, NSProcessInfo, NSString};
use wry::{WebView, WebViewExtMacOS as _};

/// A place in the page's view, from its upper left corner.
pub type Place = [f64; 2];

#[derive(Clone, Copy)]
pub enum Mouse {
    Down,
    Drag,
    Up,
}

/// Presses, moves or lets go of the mouse, as the click of this number at this place.
pub fn mouse(page: &WebView, what: Mouse, at: Place, clicks: isize) {
    let kind = match what {
        Mouse::Down => NSEventType::LeftMouseDown,
        Mouse::Drag => NSEventType::LeftMouseDragged,
        Mouse::Up => NSEventType::LeftMouseUp,
    };
    let (view, Some(event)) = (page.webview(), event(page, kind, at, clicks)) else { return };
    match what {
        Mouse::Down => view.mouseDown(&event),
        Mouse::Drag => view.mouseDragged(&event),
        Mouse::Up => view.mouseUp(&event),
    }
}

/// Moves the pointer over a place, and says whether the page takes that: WebKit has pointers only in the window that has
/// the keyboard.
pub fn hover(page: &WebView, at: Place) -> bool {
    let (view, moved) = (page.webview(), sel!(_simulateMouseMove:));
    if !view.window().is_some_and(|window| window.isKeyWindow()) || !view.respondsToSelector(moved) {
        return false;
    }
    if let Some(event) = event(page, NSEventType::MouseMoved, at, 0) {
        // SAFETY: the view has the method, which takes an event.
        let () = unsafe { msg_send![&*view, _simulateMouseMove: &*event] };
    }
    true
}

fn event(page: &WebView, kind: NSEventType, [x, y]: Place, clicks: isize) -> Option<Retained<NSEvent>> {
    let view = page.webview();
    let y = if view.isFlipped() { y } else { view.bounds().size.height - y };
    NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind,
        view.convertPoint_toView(NSPoint::new(x, y), None),
        Flags::empty(),
        NSProcessInfo::processInfo().systemUptime(),
        view.window()?.windowNumber(),
        None,
        0,
        clicks,
        if kind == NSEventType::LeftMouseUp { 0.0 } else { 1.0 },
    )
}

/// Presses a key, such as `Enter`, `ArrowDown` or `Meta+Shift+K`.
pub fn press(page: &WebView, key: &str) -> Result<(), String> {
    let Key { flags, typed, plain, code } = Key::named(key)?;
    let view = page.webview();
    let window = view.window().ok_or("the page is in no window")?;
    for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            kind,
            NSPoint::ZERO,
            flags,
            NSProcessInfo::processInfo().systemUptime(),
            window.windowNumber(),
            None,
            &NSString::from_str(&typed),
            &NSString::from_str(&plain),
            false,
            code,
        );
        let event = event.ok_or("macOS knows no such key")?;
        if kind == NSEventType::KeyDown { view.keyDown(&event) } else { view.keyUp(&event) }
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
struct Key {
    flags: Flags,
    typed: String,
    /// What it types without its modifiers.
    plain: String,
    code: u16,
}

/// The keys that type no character, as pages name them, with what macOS has for one and its place on the keyboard.
const NAMED: [(&str, char, u16); 26] = [
    ("Enter", '\r', 36),
    ("Tab", '\t', 48),
    ("Space", ' ', 49),
    ("Backspace", '\u{7f}', 51),
    ("Escape", '\u{1b}', 53),
    ("ArrowUp", '\u{f700}', 126),
    ("ArrowDown", '\u{f701}', 125),
    ("ArrowLeft", '\u{f702}', 123),
    ("ArrowRight", '\u{f703}', 124),
    ("Delete", '\u{f728}', 117),
    ("Home", '\u{f729}', 115),
    ("End", '\u{f72b}', 119),
    ("PageUp", '\u{f72c}', 116),
    ("PageDown", '\u{f72d}', 121),
    ("F1", '\u{f704}', 122),
    ("F2", '\u{f705}', 120),
    ("F3", '\u{f706}', 99),
    ("F4", '\u{f707}', 118),
    ("F5", '\u{f708}', 96),
    ("F6", '\u{f709}', 97),
    ("F7", '\u{f70a}', 98),
    ("F8", '\u{f70b}', 100),
    ("F9", '\u{f70c}', 101),
    ("F10", '\u{f70d}', 109),
    ("F11", '\u{f70e}', 103),
    ("F12", '\u{f70f}', 111),
];
/// The characters of an American keyboard by the places of their keys, with a space where the place has none.
const PLACES: &str = "asdfhgzxcv bqweryt123465=97-80]ou[ip lj'k;\\,/nm.  `";

impl Key {
    fn named(name: &str) -> Result<Self, String> {
        let (modifiers, key) = match name.rfind('+').filter(|at| *at > 0) {
            // The plus itself may be the key, as in `Meta++`.
            Some(at) if at + 1 == name.len() => (name[..at].trim_end_matches('+'), "+"),
            Some(at) => (&name[..at], &name[at + 1..]),
            None => ("", name),
        };
        let mut flags = Flags::empty();
        for modifier in modifiers.split('+').filter(|it| !it.is_empty()) {
            flags |= match modifier.to_lowercase().as_str() {
                "shift" => Flags::Shift,
                "control" | "ctrl" => Flags::Control,
                "alt" | "option" => Flags::Option,
                "meta" | "cmd" | "command" => Flags::Command,
                _ => return Err(format!("there is no key {modifier} to hold; there are Shift, Control, Alt and Meta")),
            };
        }
        if let Some((_, character, code)) = NAMED.iter().find(|(it, ..)| it.eq_ignore_ascii_case(key)) {
            let typed = character.to_string();
            return Ok(Self { flags, plain: typed.clone(), typed, code: *code });
        }
        let mut characters = key.chars();
        let (Some(character), None) = (characters.next(), characters.next()) else {
            let names: Vec<&str> = NAMED.iter().map(|(name, ..)| *name).collect();
            return Err(format!("there is no key {key}; there are single characters and {}", names.join(", ")));
        };
        if character.is_uppercase() {
            flags |= Flags::Shift;
        }
        let typed = if flags.contains(Flags::Shift) { character.to_uppercase().to_string() } else { key.to_owned() };
        let plain = character.to_lowercase().to_string();
        let code = PLACES.find(&plain).filter(|_| plain != " ").unwrap_or_default() as u16;
        Ok(Self { flags, typed, plain, code })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_their_modifiers_characters_and_places() {
        let key = |name| Key::named(name).map(|it| (it.flags, it.typed, it.code));
        assert_eq!(key("Enter"), Ok((Flags::empty(), "\r".into(), 36)));
        assert_eq!(key("Meta+k"), Ok((Flags::Command, "k".into(), 40)));
        assert_eq!(key("Ctrl+Shift+k"), Ok((Flags::Control | Flags::Shift, "K".into(), 40)));
        assert_eq!(key("A"), Ok((Flags::Shift, "A".into(), 0)));
        assert_eq!(key("m").unwrap().2, 46);
        assert_eq!(key("`").unwrap().2, 50);
        assert_eq!(key("t").unwrap().2, 17);
        assert_eq!(key("Meta++").map(|it| (it.0, it.1)), Ok((Flags::Command, "+".into())));
        assert_eq!(key("+").map(|it| it.1), Ok("+".into()));
        assert!(key("Entr").is_err() && key("Hyper+k").is_err());
    }
}
