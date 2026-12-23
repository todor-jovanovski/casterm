//! What the text under the mouse points at: a program's link (OSC 8), an address, or a file with its line.

use std::ops::Range;
use std::sync::LazyLock;

use libghostty_vt::point::{Coordinate, Point};
use regex::Regex;

use crate::Engine;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// An address, or a path as the program wrote it, with `:line` when it named one.
    pub target: String,
    pub row: u16,
    pub cols: Range<u16>,
}

static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:https?|file|castro)://[^\s<>"'`│┃]+[^\s<>"'`│┃.,;:!?)\]}]"#).expect("a valid pattern")
});
/// A path has a folder or an extension, so words and versions are not taken for files.
static PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:~|\.{1,2})?/?(?:[\w@.+\-\[\]()]+/)*[\w@.+\-\[\]()]+(?:\.[A-Za-z][\w]{0,9}|/[\w@.+\-]+)(?::\d+(?::\d+)?)?",
    )
    .expect("a valid pattern")
});

impl Engine {
    /// The link at a cell of the view.
    pub fn link_at(&self, col: u16, row: u16) -> Option<Link> {
        let point = Point::Viewport(Coordinate { x: col, y: row.into() });
        if let Ok(grid) = self.terminal.grid_ref(point) {
            let mut uri = [0; 4096];
            if let Ok(length @ 1..) = grid.hyperlink_uri(&mut uri) {
                let target = String::from_utf8_lossy(&uri[..length]).into_owned();
                return Some(Link { target, row, cols: self.link_cells(col, row, &uri[..length]) });
            }
        }
        let line = self.drawing.frame().lines.get(usize::from(row))?;
        let mut text = vec![' '; usize::from(self.size.cols)];
        for run in &line.runs {
            for (offset, character) in run.text.chars().take(run.cells.into()).enumerate() {
                if let Some(cell) = text.get_mut(usize::from(run.col) + offset) {
                    *cell = character;
                }
            }
        }
        let text: String = text.into_iter().collect();
        let at = |byte: usize| text[..byte].chars().count() as u16;
        [&*ADDRESS, &*PATH].into_iter().find_map(|pattern| {
            pattern.find_iter(&text).find_map(|found| {
                let cols = at(found.start())..at(found.end());
                cols.contains(&col).then(|| Link { target: found.as_str().to_owned(), row, cols })
            })
        })
    }

    /// The cells around one that carry the same link.
    fn link_cells(&self, col: u16, row: u16, uri: &[u8]) -> Range<u16> {
        let same = |col: u16| {
            let mut other = [0; 4096];
            self.terminal
                .grid_ref(Point::Viewport(Coordinate { x: col, y: row.into() }))
                .and_then(|grid| grid.hyperlink_uri(&mut other))
                .is_ok_and(|length| &other[..length] == uri)
        };
        let start = (0..col).rev().take_while(|col| same(*col)).last().unwrap_or(col);
        let end = (col + 1..self.size.cols).take_while(|col| same(*col)).last().unwrap_or(col);
        start..end + 1
    }
}

#[cfg(test)]
mod tests {
    use crate::engine::tests::engine;

    #[test]
    fn links_are_programs_own_addresses_and_files() {
        let mut engine = engine();
        engine.write(b"in src/main.rs:12 ok\r\nhttps://a.io/b.\r\n\x1b]8;;https://c.io\x1b\\hi\x1b]8;;\x1b\\ v1.2");
        engine.frame().unwrap();
        let target = |col, row| engine.link_at(col, row).map(|link| (link.target, link.cols));
        assert_eq!(target(6, 0), Some(("src/main.rs:12".into(), 3..17)));
        assert_eq!(target(3, 1), Some(("https://a.io/b".into(), 0..14)));
        assert_eq!(target(1, 2), Some(("https://c.io".into(), 0..2)));
        assert_eq!(target(1, 0), None);
        assert_eq!(target(5, 2), None);
    }
}
