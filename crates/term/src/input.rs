//! Keys, the mouse and pastes, as the bytes the program in the terminal expects in its current modes.

use libghostty_vt::key::{self, Action, Key, Mods};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Move,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseInput {
    pub action: MouseAction,
    /// The button pressed or released, or held during a move.
    pub button: Option<Button>,
    pub mods: Mods,
    /// The place in the grid, in device pixels.
    pub x: f32,
    pub y: f32,
}

impl Engine {
    pub fn encode_key(&mut self, press: &KeyPress) -> Result<Vec<u8>> {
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
        let size = self.size;
        let mut event = mouse::Event::new()?;
        event
            .set_action(match input.action {
                MouseAction::Press => mouse::Action::Press,
                MouseAction::Release => mouse::Action::Release,
                MouseAction::Move => mouse::Action::Motion,
            })
            .set_button(input.button.map(|button| match button {
                Button::Left => mouse::Button::Left,
                Button::Middle => mouse::Button::Middle,
                Button::Right => mouse::Button::Right,
                Button::WheelUp => mouse::Button::Four,
                Button::WheelDown => mouse::Button::Five,
            }))
            .set_mods(input.mods)
            .set_position(mouse::Position { x: input.x, y: input.y });
        self.mouse
            .set_options_from_terminal(&self.terminal)
            .set_size(mouse::EncoderSize {
                screen_width: u32::from(size.cols) * size.cell.0,
                screen_height: u32::from(size.rows) * size.cell.1,
                cell_width: size.cell.0.max(1),
                cell_height: size.cell.1.max(1),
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
        let written = paste::encode(&mut data, self.bracketed_paste(), &mut bytes)?;
        bytes.truncate(written);
        Ok(bytes)
    }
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
    fn pastes_are_bracketed_when_the_program_asked() {
        let mut engine = engine();
        assert_eq!(engine.encode_paste("hi").unwrap(), b"hi");
        engine.write(b"\x1b[?2004h");
        assert_eq!(engine.encode_paste("hi").unwrap(), b"\x1b[200~hi\x1b[201~");
    }
}
