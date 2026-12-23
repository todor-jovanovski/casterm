//! Places in a text as language servers give them, in UTF-16 units of a line, where the editor counts characters. The two
//! differ behind an emoji.

use gpui_kit::component::input::RopeExt;
use lsp_types::{Position, Range};
use ropey::Rope;

/// Where a server's place is in the text.
pub fn offset(text: &Rope, place: Position) -> usize {
    let line = text.slice_line(place.line as usize);
    let units = (place.character as usize).min(line.len_utf16());
    text.line_start_offset(place.line as usize) + line.utf16_to_byte_idx(units)
}

/// A place in the text as servers count it.
pub fn for_server(text: &Rope, offset: usize) -> Position {
    let row = text.offset_to_point(offset).row;
    let before = offset - text.line_start_offset(row);
    Position::new(row as u32, text.slice_line(row).byte_to_utf16_idx(before) as u32)
}

/// A server's range as the editor counts it.
pub fn for_editor(text: &Rope, range: Range) -> Range {
    let place = |place| text.offset_to_position(offset(text, place));
    Range::new(place(range.start), place(range.end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_emoji_is_one_character_and_two_units() {
        let text = Rope::from("a\n😀b\n");
        assert_eq!(for_server(&text, 6), Position::new(1, 2));
        assert_eq!(offset(&text, Position::new(1, 2)), 6);
        assert_eq!(offset(&text, Position::new(1, 99)), 7);
        let range = Range::new(Position::new(1, 2), Position::new(1, 3));
        assert_eq!(for_editor(&text, range), Range::new(Position::new(1, 1), Position::new(1, 2)));
    }
}
