//! Files as text. In Casterm a text's lines end with `\n` alone; how a file keeps its text otherwise is its form, which
//! it is written back in.

use encoding_rs::WINDOWS_1252;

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

#[cfg(test)]
mod tests {
    use super::*;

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
