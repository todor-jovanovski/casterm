//! A kanban board in a Markdown file, as Obsidian's Kanban plugin keeps it: a heading is a column and a list item a
//! card, so the board reads well anywhere and an agent can edit it as text.

use std::path::Path;

use anyhow::{Context, Result, bail};
use casterm_proto::paths;
use serde::Serialize;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Board {
    pub columns: Vec<Column>,
    /// What comes before the first column, such as front matter, and after the last, such as the plugin's settings.
    #[serde(skip)]
    before: String,
    #[serde(skip)]
    after: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Column {
    pub name: String,
    pub cards: Vec<Card>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Card {
    pub done: bool,
    /// Its text, whose first line is its title.
    pub text: String,
}

const FRONT_MATTER: &str = "---\n\nkanban-plugin: board\n\n---\n\n";
const COLUMNS: [&str; 4] = ["To do", "Doing", "Review", "Done"];

impl Card {
    pub fn title(&self) -> &str {
        self.text.lines().next().unwrap_or_default()
    }

    pub fn details(&self) -> &str {
        self.text.split_once('\n').map_or("", |(_, details)| details)
    }
}

/// Whether a Markdown file is a board, by the mark the Kanban plugin leaves in it.
pub fn is_board(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| text.starts_with("---") && text.contains("kanban-plugin:"))
}

impl Board {
    /// The board in a file, or a new one when there is none yet.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(Self::parse(&text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                columns: COLUMNS.map(|name| Column { name: name.into(), cards: Vec::new() }).into(),
                before: FRONT_MATTER.into(),
                after: String::new(),
            }),
            Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    /// Its columns with their cards, as one reads them.
    pub fn outline(&self) -> String {
        let columns = self.columns.iter().map(|column| {
            let cards = column.cards.iter().map(|card| {
                let done = if card.done { "[x] " } else { "" };
                format!("\n- {done}{}", card.text.replace('\n', "\n  "))
            });
            format!("{}:{}", column.name, cards.collect::<String>())
        });
        columns.collect::<Vec<_>>().join("\n")
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        paths::write(path, self.to_markdown()).with_context(|| format!("cannot write {}", path.display()))
    }

    pub fn parse(text: &str) -> Self {
        let mut board = Self::default();
        let mut lines = text.lines().peekable();
        while let Some(line) = lines.next() {
            // The plugin's settings and its archive end the board.
            if line.starts_with("%%") || line == "***" && !board.columns.is_empty() {
                board.after = std::iter::once(line).chain(lines).collect::<Vec<_>>().join("\n");
                break;
            }
            if let Some(name) = line.strip_prefix("## ") {
                board.columns.push(Column { name: name.trim().into(), cards: Vec::new() });
                continue;
            }
            let Some(column) = board.columns.last_mut() else {
                board.before.push_str(line);
                board.before.push('\n');
                continue;
            };
            let item = line.strip_prefix("- ").or_else(|| line.strip_prefix("* "));
            if let Some(item) = item {
                let (done, text) = match (item.strip_prefix("[ ] "), item.get(..4)) {
                    (Some(text), _) => (false, text),
                    (None, Some("[x] " | "[X] ")) => (true, &item[4..]),
                    _ => (false, item),
                };
                // Obsidian writes a card's line breaks as <br>.
                column.cards.push(Card { done, text: text.replace("<br>", "\n") });
            } else if let Some(card) = column.cards.last_mut()
                && let Some(more) =
                    line.strip_prefix('\t').or_else(|| line.strip_prefix("    ")).or_else(|| line.strip_prefix("  "))
            {
                card.text.push('\n');
                card.text.push_str(more);
            }
        }
        board
    }

    fn to_markdown(&self) -> String {
        let mut text = self.before.clone();
        for column in &self.columns {
            text.push_str(&format!("## {}\n\n", column.name));
            for card in &column.cards {
                let mark = if card.done { 'x' } else { ' ' };
                text.push_str(&format!("- [{mark}] {}\n", card.text.trim_end().replace('\n', "\n\t")));
            }
            text.push('\n');
        }
        if !self.after.is_empty() {
            text.push('\n');
            text.push_str(&self.after);
            text.push('\n');
        }
        text
    }

    pub fn add(&mut self, text: &str, column: Option<&str>) -> Result<()> {
        let index = match column {
            Some(name) => self.column(name)?,
            None => 0,
        };
        let done = self.is_last(index);
        let column = self.columns.get_mut(index).context("the board has no columns")?;
        column.cards.push(Card { done, text: text.trim().into() });
        Ok(())
    }

    /// Moves the card whose text starts as given to the end of a column.
    pub fn move_named(&mut self, card: &str, column: &str) -> Result<()> {
        let wanted = card.trim().to_lowercase();
        let to = self.column(column)?;
        let mut found = self.columns.iter().enumerate().flat_map(|(from, column)| {
            let cards = column.cards.iter().enumerate();
            cards.filter(|(_, card)| card.text.to_lowercase().starts_with(&wanted)).map(move |(at, _)| (from, at))
        });
        let place = found.next().with_context(|| format!("no card starts with \"{card}\""))?;
        if found.next().is_some() {
            bail!("several cards start with \"{card}\"");
        }
        let end = self.columns[to].cards.len();
        self.move_card(place, (to, end));
        Ok(())
    }

    /// Moves a card from a place, given as column and position, to another one.
    pub fn move_card(&mut self, from: (usize, usize), to: (usize, usize)) {
        if self.columns.get(from.0).is_none_or(|column| from.1 >= column.cards.len()) || to.0 >= self.columns.len() {
            return;
        }
        let mut card = self.columns[from.0].cards.remove(from.1);
        if from.0 != to.0 {
            card.done = self.is_last(to.0);
        }
        // Taking the card out moved what came after it in its own column up.
        let at = if from.0 == to.0 && from.1 < to.1 { to.1 - 1 } else { to.1 };
        let cards = &mut self.columns[to.0].cards;
        cards.insert(at.min(cards.len()), card);
    }

    /// Cards in the last column are done.
    fn is_last(&self, column: usize) -> bool {
        self.columns.len() > 1 && column + 1 == self.columns.len()
    }

    fn column(&self, name: &str) -> Result<usize> {
        let wanted = name.to_lowercase();
        self.columns.iter().position(|column| column.name.to_lowercase() == wanted).with_context(|| {
            let names: Vec<&str> = self.columns.iter().map(|column| column.name.as_str()).collect();
            format!("no column \"{name}\"; there are {}", names.join(", "))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOARD: &str = "---\n\nkanban-plugin: board\n\n---\n\n## To do\n\n- [ ] Fix the login\n\twith details\n- [ ] Write docs\n\n## Done\n\n- [x] Start\n\n\n%% kanban:settings\n```\n{}\n```\n%%\n";

    #[test]
    fn a_board_reads_and_writes_as_it_was() {
        let board = Board::parse(BOARD);
        assert_eq!(board.columns[0].cards[0].title(), "Fix the login");
        assert_eq!(board.columns[0].cards[0].details(), "with details");
        assert_eq!(board.to_markdown(), BOARD);
    }

    #[test]
    fn cards_move_by_name_and_place_and_are_done_in_the_last_column() {
        let mut board = Board::parse(BOARD);
        board.move_named("write", "done").unwrap();
        assert!(board.columns[1].cards[1].done);
        assert!(board.move_named("nothing", "done").is_err());
        board.move_card((1, 0), (1, 2));
        assert_eq!(board.columns[1].cards[1].title(), "Start");
    }
}
