//! What the user types, pastes and drops into a terminal, and what they copy from it.

use std::ops::Range;

use casterm_proto::paths;
use casterm_term::{Engine, KeyAction, shell_words};
use gpui_kit::*;

use super::{TerminalView, keys};
use crate::window::commands::Copy;
use crate::window::config::Config;

impl TerminalView {
    /// Sends what the user typed, and shows the present again if they had scrolled away.
    fn typed(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if bytes.is_empty() {
            return;
        }
        if let Some(engine) = &mut self.engine {
            engine.scroll_to_bottom();
            engine.clear_selection();
        }
        self.cursor_on = true;
        self.send(bytes);
        cx.notify();
    }

    pub fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let option_as_alt = cx.global::<Config>().window.option_as_alt;
        let stroke = &event.keystroke;
        if stroke.modifiers.platform || self.composing.is_some() {
            return;
        }
        let Some(engine) = &mut self.engine else { return };
        if keys::types_text(stroke, option_as_alt) && !engine.reports_all_keys() {
            // The system's text input delivers it, composed where the language needs it.
            return;
        }
        let action = if event.is_held { KeyAction::Repeat } else { KeyAction::Press };
        let bytes = engine.encode_key(&keys::press(stroke, action, option_as_alt)).unwrap_or_default();
        if !bytes.is_empty() {
            cx.stop_propagation();
            self.typed(bytes, cx);
        }
    }

    pub fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let option_as_alt = cx.global::<Config>().window.option_as_alt;
        if event.keystroke.modifiers.platform || self.composing.is_some() {
            return;
        }
        let Some(engine) = self.engine.as_mut().filter(|engine| engine.reports_releases()) else { return };
        let press = keys::press(&event.keystroke, KeyAction::Release, option_as_alt);
        let bytes = engine.encode_key(&press).unwrap_or_default();
        self.send(bytes);
    }

    pub fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.engine.as_ref().and_then(Engine::selected_text) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        let text = item.text().filter(|text| !text.is_empty()).unwrap_or_else(|| {
            // Agents take a picture as the path of its file.
            shell_words(&item.entries().iter().filter_map(save_picture).collect::<Vec<_>>())
        });
        self.paste_text(&text, cx);
    }

    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let bytes = self.engine.as_ref().and_then(|engine| engine.encode_paste(text).ok()).unwrap_or_default();
        self.typed(bytes, cx);
    }

    pub fn drop_files(&mut self, files: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let paths: Vec<String> = files.paths().iter().map(|path| path.to_string_lossy().into_owned()).collect();
        self.focus.focus(window, cx);
        self.paste_text(&format!("{} ", shell_words(&paths)), cx);
    }
}

/// Keeps a picture from the clipboard as a file, and answers with its path.
fn save_picture(entry: &ClipboardEntry) -> Option<String> {
    let ClipboardEntry::Image(image) = entry else { return None };
    let extension = image.format().mime_type().rsplit('/').next().unwrap_or("png");
    let path = paths::home().join("pasted").join(format!("{:x}.{extension}", image.id()));
    paths::write(&path, image.bytes()).ok()?;
    Some(path.to_string_lossy().into_owned())
}

/// The system's text input, which composes characters from several keys. The terminal's text is not its to change, so
/// it is told of none.
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.composing.as_ref().map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composing = None;
        cx.notify();
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.composing = None;
        self.typed(text.as_bytes().to_vec(), cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing = Some(text.to_owned()).filter(|text| !text.is_empty());
        cx.notify();
    }

    /// Where the input method puts its candidates: at the cursor.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let engine = self.engine.as_mut()?;
        let (width, height) = engine.size().cell;
        let cell = size(px(f32::from(width) / self.scale), px(f32::from(height) / self.scale));
        let cursor = engine.frame().ok()?.cursor?;
        let place = point(cell.width * f32::from(cursor.col), cell.height * f32::from(cursor.row));
        Some(Bounds { origin: element.origin + place, size: cell })
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}
