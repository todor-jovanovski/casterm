//! Keys, the mouse and pastes, as the bytes the program in the terminal expects in its current modes.

use libghostty_vt::key::{self, Action, Key, Mods};
use libghostty_vt::mode::Mode;
use libghostty_vt::{mouse, paste};

use crate::{Engine, Result};

#[derive(Clone, Debug, PartialEq)]
pub struct KeyPress {
    pub key: Key,
    pub mods: Mods,
    /// What the key types, when it types something.
    pub text: Option<String>,
    /// The character the key gives without shift, which the kitty protocol reports.
    pub unshifted: Option<char>,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseInput {
    pub action: mouse::Action,
    /// The button pressed or released, or held during a move. The wheel turns as buttons four, up, and five.
    pub button: Option<mouse::Button>,
    pub mods: Mods,
    /// The place in the grid, in device pixels.
    pub x: f32,
    pub y: f32,
}

impl Engine {
    pub fn encode_key(&mut self, press: &KeyPress) -> Result<Vec<u8>> {
        let bytes = self.encode(press)?;
        // The engine writes some keys as the escape codes of newer protocols though the program asked for none, and a
        // shell takes those for text.
        let code = bytes.starts_with(b"\x1b[27;") || bytes.starts_with(b"\x1b[") && bytes.ends_with(b"u");
        if code && !self.asked_for_key_codes()? { Ok(as_always(press)) } else { Ok(bytes) }
    }

    /// Whether the program asked to tell apart keys that have always come as one, by the kitty protocol or xterm's
    /// modifyOtherKeys, which the engine only shows by how it writes a key.
    fn asked_for_key_codes(&mut self) -> Result<bool> {
        let (key, mods, action) = (Key::Enter, Mods::ALT, Action::Press);
        let alt_enter = self.encode(&KeyPress { key, mods, text: None, unshifted: None, action })?;
        Ok(alt_enter != b"\x1b\r")
    }

    fn encode(&mut self, press: &KeyPress) -> Result<Vec<u8>> {
        let mut event = key::Event::new()?;
        event.set_action(press.action).set_key(press.key).set_mods(press.mods).set_utf8(press.text.clone());
        if let Some(unshifted) = press.unshifted {
            event.set_unshifted_codepoint(unshifted);
        }
        if press.text.is_some() {
            event.set_consumed_mods(press.mods & Mods::SHIFT);
        }
        let mut bytes = Vec::new();
        self.keys
            .set_options_from_terminal(&self.terminal)
            .set_macos_option_as_alt(key::OptionAsAlt::True)
            .encode_to_vec(&event, &mut bytes)?;
        Ok(bytes)
    }

    /// The bytes for a mouse event, empty when the program does not listen to it.
    pub fn encode_mouse(&mut self, input: MouseInput) -> Result<Vec<u8>> {
        let (cols, rows) = (u32::from(self.size.cols), u32::from(self.size.rows));
        let (cell_width, cell_height) = (u32::from(self.size.cell.0.max(1)), u32::from(self.size.cell.1.max(1)));
        let mut event = mouse::Event::new()?;
        event
            .set_action(input.action)
            .set_button(input.button)
            .set_mods(input.mods)
            .set_position(mouse::Position { x: input.x, y: input.y });
        self.mouse
            .set_options_from_terminal(&self.terminal)
            .set_size(mouse::EncoderSize {
                screen_width: cols * cell_width,
                screen_height: rows * cell_height,
                cell_width,
                cell_height,
                ..Default::default()
            })?
            .set_any_button_pressed(input.button.is_some())
            .set_track_last_cell(true);
        let mut bytes = Vec::new();
        self.mouse.encode_to_vec(&event, &mut bytes)?;
        Ok(bytes)
    }

    pub fn encode_paste(&self, text: &str) -> Result<Vec<u8>> {
        let mut data = text.as_bytes().to_vec();
        // Room for the brackets around the text.
        let mut bytes = vec![0; data.len() + 16];
        let written = paste::encode(&mut data, self.mode(Mode::BRACKETED_PASTE), &mut bytes)?;
        bytes.truncate(written);
        Ok(bytes)
    }
}

/// What terminals have sent for a key since before there were protocols for it: nothing for most characters with Ctrl.
fn as_always(press: &KeyPress) -> Vec<u8> {
    let typed = press.text.as_deref().and_then(|text| text.bytes().next());
    let code: &[u8] = match (press.key, typed) {
        (Key::Enter, _) => b"\r",
        (Key::Tab, _) if press.mods.contains(Mods::SHIFT) => b"\x1b[Z",
        (Key::Tab, _) => b"\t",
        (Key::Escape, _) => b"\x1b",
        (_, Some(typed @ (b'@'..=b'_' | b'a'..=b'~'))) => &[typed & 0x1f],
        // With the character above it, which has a code.
        (_, Some(b'-')) => b"\x1f",
        _ => return Vec::new(),
    };
    let escape: &[u8] = if press.mods.contains(Mods::ALT) { b"\x1b" } else { b"" };
    [escape, code].concat()
}

/// A command line, or a word of one, that a shell reads back as exactly these words.
pub fn shell_words(words: &[impl AsRef<str>]) -> String {
    let quoted = words.iter().map(AsRef::as_ref).map(|word: &str| {
        let plain = |c: char| c.is_alphanumeric() || "-_./=:@%+,".contains(c);
        if !word.is_empty() && word.chars().all(plain) {
            word.to_owned()
        } else {
            format!("'{}'", word.replace('\'', r"'\''"))
        }
    });
    quoted.collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::engine;

    #[test]
    fn keys_follow_the_modes_the_program_set() {
        let mut engine = engine();
        let press = |key, mods, text: Option<&str>| KeyPress {
            key,
            mods,
            text: text.map(Into::into),
            unshifted: None,
            action: Action::Press,
        };
        assert_eq!(engine.encode_key(&press(Key::ArrowUp, Mods::empty(), None)).unwrap(), b"\x1b[A");
        engine.write(b"\x1b[?1h");
        assert_eq!(engine.encode_key(&press(Key::ArrowUp, Mods::empty(), None)).unwrap(), b"\x1bOA");
        assert_eq!(engine.encode_key(&press(Key::C, Mods::CTRL, None)).unwrap(), b"\x03");
        assert_eq!(engine.encode_key(&press(Key::A, Mods::empty(), Some("a"))).unwrap(), b"a");
    }

    #[test]
    fn programs_get_only_the_key_codes_they_asked_for() {
        let press = |key, mods, text: Option<&str>| KeyPress {
            key,
            mods,
            text: text.map(Into::into),
            unshifted: text.and_then(|text| text.chars().next()).map(|it| it.to_ascii_lowercase()),
            action: Action::Press,
        };
        let (ctrl, shift, alt) = (Mods::CTRL, Mods::SHIFT, Mods::ALT);
        let ctrl_i = press(Key::I, ctrl, Some("i"));
        let shift_enter = press(Key::Enter, shift, None);
        let shift_tab = press(Key::Tab, shift, None);

        let mut shell = engine();
        let presses = [
            (&ctrl_i, "\t"),
            (&shift_enter, "\r"),
            (&shift_tab, "\x1b[Z"),
            (&press(Key::M, ctrl, Some("m")), "\r"),
            (&press(Key::BracketLeft, ctrl, Some("[")), "\x1b"),
            (&press(Key::Space, ctrl, Some(" ")), "\0"),
            (&press(Key::Digit2, ctrl | shift, Some("@")), "\0"),
            (&press(Key::Minus, ctrl, Some("-")), "\x1f"),
            (&press(Key::Minus, ctrl | shift, Some("_")), "\x1f"),
            (&press(Key::A, ctrl | shift, Some("A")), "\x01"),
            (&press(Key::Tab, alt | shift, None), "\x1b\x1b[Z"),
            (&press(Key::A, ctrl | alt | shift, Some("A")), "\x1b\x01"),
            (&press(Key::Semicolon, ctrl, Some(";")), ""),
        ];
        for (press, sent) in presses {
            assert_eq!(String::from_utf8(shell.encode_key(press).unwrap()).unwrap(), sent, "{press:?}");
        }

        let mut vim = engine();
        vim.write(b"\x1b[>4;2m");
        assert_eq!(vim.encode_key(&ctrl_i).unwrap(), b"\x1b[27;5;105~");
        assert_eq!(vim.encode_key(&shift_enter).unwrap(), b"\x1b[27;2;13~");

        let mut agent = engine();
        agent.write(b"\x1b[>1u");
        assert_eq!(agent.encode_key(&ctrl_i).unwrap(), b"\x1b[105;5u");
        assert_eq!(agent.encode_key(&shift_tab).unwrap(), b"\x1b[9;2u");
    }

    #[test]
    fn a_shell_reads_quoted_words_back() {
        assert_eq!(shell_words(&["ls", "a b", "it's", "", "x=1"]), r"ls 'a b' 'it'\''s' '' x=1");
    }

    #[test]
    fn pastes_are_bracketed_when_the_program_asked() {
        let mut engine = engine();
        assert_eq!(engine.encode_paste("hi").unwrap(), b"hi");
        engine.write(b"\x1b[?2004h");
        assert_eq!(engine.encode_paste("hi").unwrap(), b"\x1b[200~hi\x1b[201~");
    }
}
