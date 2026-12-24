//! The keys of a US keyboard, by their names and by what they type. The window names keys by it for a layout without
//! Latin letters too, such as the Macedonian one.

use libghostty_vt::key::{Action, Key, Mods};

use crate::KeyPress;

/// The keys that are no letters, without Shift and with it.
const PLAIN: &str = "`1234567890-=[]\\;',./";
const SHIFTED: &str = "~!@#$%^&*()_+{}|:\"<>?";

/// What the key with a character on it types without Shift and with it.
pub fn types(character: char) -> Option<(char, char)> {
    if character.is_ascii_alphabetic() {
        return Some((character.to_ascii_lowercase(), character.to_ascii_uppercase()));
    }
    PLAIN.chars().zip(SHIFTED.chars()).find(|(plain, shifted)| character == *plain || character == *shifted)
}

/// The one character of a text that has no more.
pub fn single(text: &str) -> Option<char> {
    let mut characters = text.chars();
    characters.next().filter(|_| characters.next().is_none())
}

/// A key that types nothing, by its name.
pub fn named(key: &str) -> Option<Key> {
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

/// The key with a character on a US keyboard, and what it types without Shift and with it.
pub fn on_us_keyboard(character: char) -> Option<(Key, char, char)> {
    if character == ' ' {
        return Some((Key::Space, ' ', ' '));
    }
    let (plain, shifted) = types(character)?;
    // The engine numbers letters and digits in their order.
    let nth = |first: Key, from: char| Key::try_from(first as i32 + plain as i32 - from as i32).ok();
    let key = match plain {
        'a'..='z' => nth(Key::A, 'a')?,
        '0'..='9' => nth(Key::Digit0, '0')?,
        '-' => Key::Minus,
        '=' => Key::Equal,
        '[' => Key::BracketLeft,
        ']' => Key::BracketRight,
        '\\' => Key::Backslash,
        ';' => Key::Semicolon,
        '\'' => Key::Quote,
        '`' => Key::Backquote,
        ',' => Key::Comma,
        '.' => Key::Period,
        '/' => Key::Slash,
        _ => return None,
    };
    Some((key, plain, shifted))
}

impl KeyPress {
    /// A key by its name with what is held, such as `Enter`, `Down`, `Ctrl+C` or `Shift+Tab`.
    pub fn named(name: &str) -> Option<Self> {
        // The plus itself may be the key, as in `Ctrl++`.
        let at = name[..name.len().checked_sub(1)?].rfind('+');
        let (held, key) = at.map_or(("", name), |at| (&name[..at], &name[at + 1..]));
        let mut mods = Mods::empty();
        for held in held.split('+').filter(|held| !held.is_empty()) {
            mods |= match held.to_lowercase().as_str() {
                "ctrl" | "control" => Mods::CTRL,
                "shift" => Mods::SHIFT,
                "alt" | "option" => Mods::ALT,
                "cmd" | "meta" | "super" => Mods::SUPER,
                _ => return None,
            };
        }
        let lower = key.to_lowercase();
        if let Some(key) = named(lower.strip_prefix("arrow").unwrap_or(&lower)) {
            return Some(Self { key, mods, text: None, unshifted: None, action: Action::Press });
        }
        let character = if lower == "space" { ' ' } else { single(key)? };
        let (key, plain, shifted) = on_us_keyboard(character)?;
        if character == shifted && plain != shifted {
            mods |= Mods::SHIFT;
        }
        let typed = if mods.contains(Mods::SHIFT) { shifted } else { plain };
        Some(Self { key, mods, text: Some(typed.to_string()), unshifted: Some(plain), action: Action::Press })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::engine;

    #[test]
    fn keys_by_their_names_are_what_the_program_would_get() {
        let mut engine = engine();
        let mut sent = |name: &str| String::from_utf8(engine.encode_key(&KeyPress::named(name)?).ok()?).ok();
        let keys = [
            ("Enter", "\r"),
            ("Ctrl+C", "\x03"),
            ("ctrl+c", "\x03"),
            ("Down", "\x1b[B"),
            ("ArrowUp", "\x1b[A"),
            ("Shift+Tab", "\x1b[Z"),
            ("Escape", "\x1b"),
            ("y", "y"),
            ("Y", "Y"),
            ("Shift+y", "Y"),
            ("Space", " "),
            ("+", "+"),
        ];
        for (name, bytes) in keys {
            assert_eq!(sent(name).as_deref(), Some(bytes), "{name}");
        }
        assert_eq!((sent("Entr"), sent("Hyper+c"), sent("")), (None, None, None));
    }
}
