//! The window's keys and mouse buttons as the terminal engine knows them.

use casterm_term::keys::{named, on_us_keyboard, single};
use casterm_term::{Button, Key, KeyAction, KeyPress, Mods};
use gpui_kit::{Keystroke, Modifiers, MouseButton};

pub fn mods(modifiers: Modifiers) -> Mods {
    let mut mods = Mods::empty();
    mods.set(Mods::SHIFT, modifiers.shift);
    mods.set(Mods::CTRL, modifiers.control);
    mods.set(Mods::ALT, modifiers.alt);
    mods.set(Mods::SUPER, modifiers.platform);
    mods
}

pub fn button(button: MouseButton) -> Option<Button> {
    match button {
        MouseButton::Left => Some(Button::Left),
        MouseButton::Middle => Some(Button::Middle),
        MouseButton::Right => Some(Button::Right),
        MouseButton::Navigate(_) => None,
    }
}

/// Whether a key only types its character, which then comes from the system's text input.
pub fn types_text(keystroke: &Keystroke, option_as_alt: bool) -> bool {
    let Modifiers { control, alt, platform, function, .. } = keystroke.modifiers;
    !control && !platform && !function && (!alt || !option_as_alt) && named(&keystroke.key).is_none()
}

/// A key as the engine takes it. `shift` is whether Shift is held, which the window's keys leave out when it gave
/// another character, as `_`.
pub fn press(keystroke: &Keystroke, shift: bool, action: KeyAction, option_as_alt: bool) -> KeyPress {
    let mut mods = mods(keystroke.modifiers);
    let character = if keystroke.key == "space" { Some(' ') } else { single(&keystroke.key) };
    let Some(character) = character else {
        return KeyPress {
            key: named(&keystroke.key).unwrap_or(Key::Unidentified),
            mods,
            text: None,
            unshifted: None,
            action,
        };
    };
    let (key, lower, upper) = on_us_keyboard(character).unwrap_or((Key::Unidentified, character, character));
    let shifted = keystroke.modifiers.shift || shift && character == upper;
    mods.set(Mods::SHIFT, shifted);
    let (typed, own) = if shifted { (upper, lower) } else { (character, character) };

    let Modifiers { control, alt, platform, .. } = keystroke.modifiers;
    if control || platform || alt && option_as_alt {
        // The key's own character, rather than the special one Option would type.
        return KeyPress { key, mods, text: Some(typed.to_string()), unshifted: Some(own), action };
    }
    mods.remove(Mods::ALT);
    let text = keystroke.key_char.clone();
    // The window names the keys of another alphabet by the Latin letters on them.
    let foreign = text.as_deref().and_then(single).filter(|typed| !alt && !typed.is_ascii());
    let own = foreign.and_then(|typed| typed.to_lowercase().next()).unwrap_or(own);
    KeyPress { key, mods, text, unshifted: Some(own), action }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key as macOS gives it, with what it types and whether Shift is held.
    fn pressed(key: &'static str, typed: Option<&str>, shift: bool) -> (Key, Mods, Option<String>, Option<char>) {
        let keystroke = Keystroke { key_char: typed.map(Into::into), ..Keystroke::parse(key).unwrap() };
        let KeyPress { key, mods, text, unshifted, .. } = press(&keystroke, shift, KeyAction::Press, true);
        (key, mods, text, unshifted)
    }

    #[test]
    fn a_key_is_itself_whatever_is_held_with_it() {
        let ctrl_shift = Mods::CTRL | Mods::SHIFT;
        assert_eq!(pressed("tab", Some("\t"), false), (Key::Tab, Mods::empty(), None, None));
        assert_eq!(pressed("ctrl-space", Some(" "), false), (Key::Space, Mods::CTRL, Some(" ".into()), Some(' ')));
        assert_eq!(pressed("ctrl-shift-a", None, true), (Key::A, ctrl_shift, Some("A".into()), Some('a')));
        // Shift is only in the character here.
        assert_eq!(pressed("ctrl-_", None, true), (Key::Minus, ctrl_shift, Some("_".into()), Some('-')));
        assert_eq!(pressed("ctrl-!", None, true), (Key::Digit1, ctrl_shift, Some("!".into()), Some('1')));
        // Where the character is on a key of its own, or needs Shift on this keyboard alone, there is none to tell of.
        assert_eq!(pressed("ctrl-+", None, false), (Key::Equal, Mods::CTRL, Some("+".into()), Some('+')));
        assert_eq!(pressed("ctrl-/", None, true), (Key::Slash, Mods::CTRL, Some("/".into()), Some('/')));
        assert_eq!(pressed("alt-e", Some("´"), false), (Key::E, Mods::ALT, Some("e".into()), Some('e')));
        // Another alphabet's key goes by the Latin letter on it, but for what it types.
        assert_eq!(pressed("c", Some("ц"), false), (Key::C, Mods::empty(), Some("ц".into()), Some('ц')));
        assert_eq!(pressed("ctrl-c", None, false), (Key::C, Mods::CTRL, Some("c".into()), Some('c')));
    }
}
