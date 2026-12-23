//! A terminal's stream: what a connection carries once `attach` has answered.
//!
//! Each frame is a byte that names it, its length as four little-endian bytes, and its bytes. The daemon's terminal
//! and the client's read the same output in the same order, resizes included, so their screens never differ. A
//! connection carries one terminal, so a client that reads slowly holds back only its own.

use std::io::{self, Read, Write};

#[derive(Clone, Debug, PartialEq)]
pub enum Frame {
    /// The screen and its scrollback so far, in the format the client asked for. Replaces what the client has.
    Snapshot(Vec<u8>),
    Output(Vec<u8>),
    /// The terminal has this many columns and rows from here on; from a client, a wish for that size. A cell's size is in
    /// device pixels, and 0 from a client that does not know it.
    Size { cols: u16, rows: u16, cell: (u16, u16) },
    Exited(i32),
    /// What the user typed, encoded for the program.
    Input(Vec<u8>),
    /// Whether the user looks at the terminal, which marks its agent's news as seen.
    Focus(bool),
}

/// No frame is longer, so a broken stream cannot ask for all memory.
const MAX_LENGTH: usize = 256 << 20;

impl Frame {
    pub fn encode(&self) -> Vec<u8> {
        let (tag, body): (u8, &[u8]) = match self {
            Self::Snapshot(bytes) => (0, bytes),
            Self::Output(bytes) => (1, bytes),
            Self::Size { cols, rows, cell } => {
                (2, &[*cols, *rows, cell.0, cell.1].map(u16::to_le_bytes).concat())
            }
            Self::Exited(code) => (3, &code.to_le_bytes()),
            Self::Input(bytes) => (4, bytes),
            Self::Focus(focused) => (5, &[u8::from(*focused)]),
        };
        let mut frame = Vec::with_capacity(5 + body.len());
        frame.push(tag);
        frame.extend((body.len() as u32).to_le_bytes());
        frame.extend(body);
        frame
    }

    /// The length of a frame's body, from its header.
    pub fn body_length(header: [u8; 5]) -> io::Result<usize> {
        let length = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
        if length > MAX_LENGTH { Err(invalid("a frame too long")) } else { Ok(length) }
    }

    pub fn decode(tag: u8, body: Vec<u8>) -> io::Result<Self> {
        let short = || invalid("a frame too short");
        Ok(match tag {
            0 => Self::Snapshot(body),
            1 => Self::Output(body),
            2 => {
                let numbers = *body.first_chunk::<8>().ok_or_else(short)?;
                let at = |index| u16::from_le_bytes([numbers[index], numbers[index + 1]]);
                Self::Size { cols: at(0), rows: at(2), cell: (at(4), at(6)) }
            }
            3 => Self::Exited(i32::from_le_bytes(*body.first_chunk::<4>().ok_or_else(short)?)),
            4 => Self::Input(body),
            5 => Self::Focus(body.first().is_some_and(|byte| *byte != 0)),
            _ => return Err(invalid("an unknown frame")),
        })
    }

    pub fn write(&self, to: &mut impl Write) -> io::Result<()> {
        to.write_all(&self.encode())
    }

    /// The next frame, or `None` at the stream's end.
    pub fn read(from: &mut impl Read) -> io::Result<Option<Self>> {
        let mut header = [0; 5];
        match from.read_exact(&mut header) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            read => read?,
        }
        let mut body = vec![0; Self::body_length(header)?];
        from.read_exact(&mut body)?;
        Self::decode(header[0], body).map(Some)
    }
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("the terminal stream holds {what}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_survive_the_stream() {
        let frames = [
            Frame::Snapshot(vec![1, 2, 3]),
            Frame::Output(b"hello".to_vec()),
            Frame::Size { cols: 120, rows: 40, cell: (17, 34) },
            Frame::Exited(-1),
            Frame::Input(Vec::new()),
            Frame::Focus(true),
        ];
        let mut stream = Vec::new();
        frames.iter().for_each(|frame| frame.write(&mut stream).unwrap());
        let mut reader = stream.as_slice();
        for frame in frames {
            assert_eq!(Frame::read(&mut reader).unwrap(), Some(frame));
        }
        assert_eq!(Frame::read(&mut reader).unwrap(), None);
    }
}
