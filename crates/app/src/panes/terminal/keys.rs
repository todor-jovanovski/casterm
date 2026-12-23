//! The window's keys and mouse buttons as the terminal engine knows them.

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

pub fn press(keystroke: &Keystroke, action: KeyAction, option_as_alt: bool) -> KeyPress {
    let mut mods = mods(keystroke.modifiers);
    let mut characters = keystroke.key.chars();
    let single = characters.next().filter(|_| characters.next().is_none());
    let key = named(&keystroke.key).or_else(|| single.and_then(printable)).unwrap_or(Key::Unidentified);
    let plain = !keystroke.modifiers.control && !keystroke.modifiers.platform;
    let text = match single {
        // Option gives Alt and the key itself, rather than the special character Option would type.
        Some(character) if plain && keystroke.modifiers.alt && option_as_alt => {
            Some(if keystroke.modifiers.shift { character.to_uppercase().collect() } else { character.to_string() })
        }
        Some(_) if plain => {
            if keystroke.modifiers.alt {
                mods.remove(Mods::ALT);
            }
            keystroke.key_char.clone()
        }
        _ => None,
    };
    KeyPress { key, mods, text, unshifted: single.map(|character| character.to_ascii_lowercase()), action }
}

fn named(key: &str) -> Option<Key> {
    Some(match key {
        "enter" => Key::Enter,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "escape" => Key::Escape,
        "delete" => Key::Delete,
        "insert" => Key::Insert,
        "up" => Key::ArrowUp,
        "down" => Key::ArrowDown,
        "left" => Key::ArrowLeft,
        "right" => Key::ArrowRight,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f5" => Key::F5,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f10" => Key::F10,
        "f11" => Key::F11,
        "f12" => Key::F12,
        _ => return None,
    })
}

fn printable(character: char) -> Option<Key> {
    // The engine numbers letters and digits in their order.
    let nth =
        |first: Key, from: char| Key::try_from(first as i32 + character.to_ascii_lowercase() as i32 - from as i32);
    Some(match character {
        'a'..='z' | 'A'..='Z' => return nth(Key::A, 'a').ok(),
        '0'..='9' => return nth(Key::Digit0, '0').ok(),
        ' ' => Key::Space,
        '-' | '_' => Key::Minus,
        '=' | '+' => Key::Equal,
        '[' | '{' => Key::BracketLeft,
        ']' | '}' => Key::BracketRight,
        '\\' | '|' => Key::Backslash,
        ';' | ':' => Key::Semicolon,
        '\'' | '"' => Key::Quote,
        '`' | '~' => Key::Backquote,
        ',' | '<' => Key::Comma,
        '.' | '>' => Key::Period,
        '/' | '?' => Key::Slash,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_and_digits_are_their_own_keys() {
        let keys = ['a', 'Z', '0', '9', '/', 'é'].map(printable);
        assert_eq!(keys, [Some(Key::A), Some(Key::Z), Some(Key::Digit0), Some(Key::Digit9), Some(Key::Slash), None]);
    }
}
