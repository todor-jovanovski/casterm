//! Files as text, and what differs between two texts. In Casterm a text's lines end with `\n` alone; how a file keeps its
//! text otherwise is its form, which it is written back in.

use std::ops::Range;

use encoding_rs::WINDOWS_1252;
use similar::{Algorithm, DiffOp, capture_diff_slices};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Form {
    encoding: Encoding,
    /// Whether its lines end with a carriage return too.
    returns: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Encoding {
    #[default]
    Utf8,
    /// With a mark at its start, as Visual Studio writes it.
    MarkedUtf8,
    Utf16Le,
    Utf16Be,
    /// Whatever is none of the others: every byte is a character of it, so none is lost.
    Windows1252,
}

const UTF8_MARK: &[u8] = b"\xEF\xBB\xBF";
const UTF16_LE_MARK: &[u8] = b"\xFF\xFE";
const UTF16_BE_MARK: &[u8] = b"\xFE\xFF";

/// The text a file holds and the form it has there, or `None` when it is no text.
pub fn read(bytes: &[u8]) -> Option<(String, Form)> {
    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let (pairs, rest) = bytes.as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|pair| unit(*pair)).collect();
        String::from_utf16(&units).ok().filter(|_| rest.is_empty())
    };
    let (text, encoding) = if let Some(rest) = bytes.strip_prefix(UTF16_LE_MARK) {
        (utf16(rest, u16::from_le_bytes)?, Encoding::Utf16Le)
    } else if let Some(rest) = bytes.strip_prefix(UTF16_BE_MARK) {
        (utf16(rest, u16::from_be_bytes)?, Encoding::Utf16Be)
    } else if bytes.contains(&0) {
        return None;
    } else {
        let marked = bytes.strip_prefix(UTF8_MARK);
        match str::from_utf8(marked.unwrap_or(bytes)) {
            Ok(text) => (text.to_owned(), if marked.is_some() { Encoding::MarkedUtf8 } else { Encoding::Utf8 }),
            Err(_) => (WINDOWS_1252.decode_without_bom_handling(bytes).0.into_owned(), Encoding::Windows1252),
        }
    };
    let ends = text.matches('\n').count();
    // A file that ends its lines in both ways keeps each as it is.
    let returns = ends > 0 && text.matches("\r\n").count() == ends;
    let form = Form { encoding, returns };
    Some((form.lines(text), form))
}

impl Form {
    /// A text for a file of this form, which may come with the file's own line endings.
    pub fn lines(self, text: String) -> String {
        if self.returns && text.contains('\r') { text.replace("\r\n", "\n") } else { text }
    }

    /// The bytes of a text in this form, or what it cannot hold.
    pub fn write(self, text: &str) -> Result<Vec<u8>, String> {
        let returned = self.returns.then(|| text.replace("\r\n", "\n").replace('\n', "\r\n"));
        let text = returned.as_deref().unwrap_or(text);
        Ok(match self.encoding {
            Encoding::Utf8 => text.as_bytes().to_vec(),
            Encoding::MarkedUtf8 => [UTF8_MARK, text.as_bytes()].concat(),
            Encoding::Utf16Le => {
                [UTF16_LE_MARK, &text.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>()].concat()
            }
            Encoding::Utf16Be => {
                [UTF16_BE_MARK, &text.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>()].concat()
            }
            Encoding::Windows1252 => {
                let fits = |text: &str| !WINDOWS_1252.encode(text).2;
                if let Some(other) = text.chars().find(|c| !c.is_ascii() && !fits(c.encode_utf8(&mut [0; 4]))) {
                    return Err(format!("the file is in Windows-1252, which has no {other}"));
                }
                WINDOWS_1252.encode(text).0.into_owned()
            }
        })
    }
}

/// The lines that differ between two texts, in the one and in the other.
pub fn differences(old: &[&str], new: &[&str]) -> Vec<(Range<usize>, Range<usize>)> {
    let mut found: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    for run in capture_diff_slices(Algorithm::Patience, old, new) {
        if matches!(run, DiffOp::Equal { .. }) {
            continue;
        }
        let (old, new) = (run.old_range(), run.new_range());
        match found.last_mut() {
            Some(last) if last.0.end == old.start && last.1.end == new.start => {
                (last.0.end, last.1.end) = (old.end, new.end);
            }
            _ => found.push((old, new)),
        }
    }
    found
}

fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// The changes that make one text of another, as ranges of its bytes, each as small as it can be.
pub fn changes(old: &str, new: &str) -> Vec<(Range<usize>, String)> {
    let (old_lines, new_lines) = (lines(old), lines(new));
    let starts = |lines: &[&str]| {
        let ends = lines.iter().scan(0, |end, line| {
            *end += line.len();
            Some(*end)
        });
        std::iter::once(0).chain(ends).collect::<Vec<usize>>()
    };
    let (old_starts, new_starts) = (starts(&old_lines), starts(&new_lines));
    let change = |(from, to): (Range<usize>, Range<usize>)| {
        let (start, end) = (old_starts[from.start], old_starts[from.end]);
        let (was, is) = (&old[start..end], &new[new_starts[to.start]..new_starts[to.end]]);
        let same = |(a, b): &(char, char)| a == b;
        let before: usize = was.chars().zip(is.chars()).take_while(same).map(|(c, _)| c.len_utf8()).sum();
        let (was, is) = (&was[before..], &is[before..]);
        let after: usize = was.chars().rev().zip(is.chars().rev()).take_while(same).map(|(c, _)| c.len_utf8()).sum();
        (start + before..end - after, is[..is.len() - after].to_owned())
    };
    differences(&old_lines, &new_lines).into_iter().map(change).collect()
}

/// What two people made of one text, together, or `None` where both changed the same lines.
pub fn merge(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let (base, ours, theirs) = (lines(base), lines(ours), lines(theirs));
    let changes = |new: &[&str]| {
        let differences = differences(&base, new).into_iter();
        differences.map(|(from, to)| (from.start, from.end, new[to].concat())).collect::<Vec<_>>()
    };
    let mut all = [changes(&ours), changes(&theirs)].concat();
    all.sort();
    // What both did alike is done once.
    all.dedup();
    let (mut text, mut done) = (String::new(), 0);
    for (index, (start, end, lines)) in all.iter().enumerate() {
        let alike = index.checked_sub(1).is_some_and(|before| all[before].0 == *start && all[before].1 == *start);
        // Two that put lines in the same place may mean either order.
        if *start < done || alike && start == end {
            return None;
        }
        text.extend(base[done..*start].iter().copied());
        text.push_str(lines);
        done = *end;
    }
    text.extend(base[done..].iter().copied());
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_changes_between_two_texts_are_small_and_make_one_of_the_other() {
        let made = |old: &str, new: &str| {
            let changes = changes(old, new);
            let mut text = old.to_owned();
            changes.iter().rev().for_each(|(range, new)| text.replace_range(range.clone(), new));
            assert_eq!(text, new);
            changes
        };
        let changes = made("one\ntwo é\nthree\nfour\n", "zero\none\ntwo è\nthree\nfour!\n");
        assert_eq!(changes, [(0..0, "zero\n".into()), (8..10, "è".into()), (21..21, "!".into())]);
        assert_eq!(made("a\n", "a\nb"), [(2..2, "b".into())]);
        assert_eq!(made("", "a"), [(0..0, "a".into())]);
        assert_eq!(made("a\n", "a\n"), []);
    }

    #[test]
    fn two_people_change_a_text_together_unless_they_change_the_same_lines() {
        let base = "1\n2\n3\n4\n";
        assert_eq!(merge(base, "one\n2\n3\n4\n", "1\n2\n3\nfour\n5\n").unwrap(), "one\n2\n3\nfour\n5\n");
        assert_eq!(merge(base, "1\ntwo\n3\n4\n", "1\n2\nthree\n4\n").unwrap(), "1\ntwo\nthree\n4\n");
        assert_eq!(merge(base, "1\ntwo\n3\n4\n", "1\ntwo\n3\n").unwrap(), "1\ntwo\n3\n");
        assert_eq!(merge(base, "1\ntwo\n3\n4\n", "1\nzwei\n3\n4\n"), None);
        assert_eq!(merge(base, "1\na\n2\n3\n4\n", "1\nb\n2\n3\n4\n"), None);
        assert_eq!(merge(base, "1\na\n2\n3\n4\n", "1\n3\n4\n").unwrap(), "1\na\n3\n4\n");
        assert_eq!(merge(base, "1\n2x\n3\n4\n", "1\n"), None);
    }

    #[test]
    fn a_file_is_written_as_it_was_read_and_changes_keep_its_form() {
        let changed = |bytes: &[u8], from: &str, to: &str| {
            let (text, form) = read(bytes).unwrap();
            assert_eq!(form.write(&text).unwrap(), bytes);
            assert!(!form.returns || !text.contains('\r'));
            form.write(&text.replace(from, to))
        };
        assert_eq!(changed(b"a\nb", "b", "é").unwrap(), b"a\n\xC3\xA9");
        assert_eq!(changed(b"\xEF\xBB\xBFa\r\nb\r\n", "b", "c\nd").unwrap(), b"\xEF\xBB\xBFa\r\nc\r\nd\r\n");
        assert_eq!(changed(b"a\r\nb\nc\r\n", "b", "d").unwrap(), b"a\r\nd\nc\r\n");
        assert_eq!(changed(b"\xFF\xFEa\0\r\0\n\0", "a", "é").unwrap(), b"\xFF\xFE\xE9\0\r\0\n\0");
        assert_eq!(changed(b"\xFE\xFF\0a", "a", "é").unwrap(), b"\xFE\xFF\0\xE9");
        let every_byte: Vec<u8> = (1..=255).collect();
        assert_eq!(changed(&every_byte, "A", "€").unwrap()[64], 0x80);
        assert!(changed(b"caf\xE9", "caf", "漢").unwrap_err().ends_with("has no 漢"));
        assert_eq!((read(b"a\0b"), read(b"\xFF\xFEa")), (None, None));
    }
}
