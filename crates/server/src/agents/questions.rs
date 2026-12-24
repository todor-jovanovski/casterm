//! What an agent asks and which answers it offers, read off its screen, where the chosen answer has a mark before it.
//! It is answered as the user would do it: with the answer's number, or by going to it and pressing Enter.

use casterm_proto::Ask;
use casterm_term::{Key, KeyAction, KeyPress, Mods};

/// A question as it stands on the screen.
#[derive(Debug, PartialEq)]
pub struct Question {
    pub ask: Ask,
    /// The answer that has the mark.
    chosen: usize,
    is_numbered: bool,
}

const MARKS: &str = "❯›→▶●◉>";
/// What sets apart a column beside the answers, which shows what one of them would look like.
const BESIDE: &str = "▏│┃║";
/// Where a frame's edge begins, into which some agents write names and keys.
const CORNERS: &str = "╭╰┌└┏┗╔╚";
/// Lines that belong to an answer, such as what it means and what it would look like, before the next one.
const LINES_BETWEEN: usize = 12;
/// Lines below the answers, such as how to choose. An agent that asks does so at the end of its screen, and what has
/// marks and numbers above that is something it said.
const LINES_BELOW: usize = 6;
/// Numbers are single keys.
const MOST_ANSWERS: usize = 9;
/// What a question is about takes no more lines than this, or it is something else, such as an edit.
const LINES_OF_DETAIL: usize = 3;

/// A line that may be an answer.
struct Line<'a> {
    is_marked: bool,
    number: Option<usize>,
    /// Where its words begin.
    column: usize,
    words: &'a str,
}

impl<'a> Line<'a> {
    fn of(line: &'a str) -> Self {
        let beside = line.char_indices().find(|(at, c)| BESIDE.contains(*c) && line[..*at].ends_with("  "));
        let line = beside.map(|(at, _)| line[..at].trim_end()).filter(|own| !own.is_empty()).unwrap_or(line);
        let rest = line.trim_start();
        let mut column = line.chars().count() - rest.chars().count();
        let marked = rest.strip_prefix(|c| MARKS.contains(c)).filter(|rest| rest.starts_with(' '));
        let words = marked.map_or(rest, str::trim_start);
        column += rest.chars().count() - words.chars().count();
        let digits = words.len() - words.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let after = words[digits..].strip_prefix(['.', ')']).filter(|after| digits > 0 && after.starts_with(' '));
        let number = after.and_then(|_| words[..digits].parse().ok());
        let words = after.map_or(words, str::trim_start).trim_end();
        Self { is_marked: marked.is_some(), number, column, words }
    }
}

impl Question {
    pub fn read(screen: &str) -> Option<Self> {
        let lines: Vec<&str> = screen.lines().map(inside_frame).collect();
        let marked = (0..lines.len()).rev().filter(|at| Line::of(lines[*at]).is_marked);
        let (places, is_numbered, chosen) = marked.filter_map(|at| answers(&lines, at)).next()?;
        let below = lines[places[places.len() - 1] + 1..].iter().filter(|line| !is_blank(line));
        if below.count() > LINES_BELOW {
            return None;
        }
        let answers: Vec<String> = places.iter().map(|at| Line::of(lines[*at]).words.to_owned()).collect();
        let (question, detail) = asked(&lines[..places[0]]);
        // Lines without numbers may be anything, unless something is asked before them.
        let question = question.filter(|question| is_numbered || question.ends_with(['?', ':']))?;
        let ask = Ask { question, detail, answers };
        Some(Self { ask, chosen, is_numbered })
    }

    /// The keys that give one of its answers, which programs take one at a time.
    pub fn keys_to(&self, answer: usize) -> Vec<KeyPress> {
        if self.is_numbered {
            let digit = char::from_digit(answer as u32 + 1, 10).unwrap_or('1');
            let key = Key::try_from(Key::Digit0 as i32 + answer as i32 + 1).unwrap_or(Key::Unidentified);
            return vec![press(key, Some(digit))];
        }
        let (key, steps) = if answer < self.chosen {
            (Key::ArrowUp, self.chosen - answer)
        } else {
            (Key::ArrowDown, answer - self.chosen)
        };
        (0..steps).map(|_| press(key, None)).chain([press(Key::Enter, None)]).collect()
    }
}

fn press(key: Key, typed: Option<char>) -> KeyPress {
    KeyPress { key, mods: Mods::empty(), text: typed.map(Into::into), unshifted: typed, action: KeyAction::Press }
}

/// A line without the frame some agents draw around their questions.
fn inside_frame(line: &str) -> &str {
    let is_frame = |c: char| matches!(c, '│' | '┃' | '║' | '|');
    let trimmed = line.trim();
    if trimmed.starts_with(is_frame) { trimmed.trim_matches(is_frame) } else { line }
}

/// Whether a line is empty, or only drawn to set things apart, as a frame's edge is with whatever is written into it.
fn is_blank(line: &str) -> bool {
    line.trim_start().starts_with(|c| CORNERS.contains(c))
        || line.chars().all(|c| c.is_whitespace() || ('\u{2500}'..='\u{257f}').contains(&c) || c == '-')
}

/// The lines of the answers around the marked one, whether they are numbered, and which of them has the mark.
fn answers(lines: &[&str], marked: usize) -> Option<(Vec<usize>, bool, usize)> {
    let own = Line::of(lines[marked]);
    let mut places = vec![marked];
    if let Some(number) = own.number {
        let mut find = |numbers: &mut dyn Iterator<Item = usize>, step: isize| {
            let mut from = marked;
            for number in numbers {
                let near = (1..=LINES_BETWEEN).filter_map(|by| from.checked_add_signed(step * by as isize));
                let next =
                    near.take_while(|at| *at < lines.len()).find(|at| Line::of(lines[*at]).number == Some(number));
                let Some(next) = next else { return number };
                places.push(next);
                from = next;
            }
            0
        };
        // A list whose start is out of sight has numbers nobody can be sure of.
        if find(&mut (1..number).rev(), -1) != 0 {
            return None;
        }
        find(&mut (number + 1..=MOST_ANSWERS), 1);
    } else {
        let is_beside = |at: &usize| {
            let line = Line::of(lines[*at]);
            !line.is_marked && line.number.is_none() && line.column == own.column && !is_blank(lines[*at])
        };
        places.extend((0..marked).rev().take_while(is_beside));
        places.extend((marked + 1..lines.len()).take_while(is_beside));
    }
    places.sort_unstable();
    let chosen = places.iter().position(|at| *at == marked)?;
    (2..=MOST_ANSWERS).contains(&places.len()).then_some((places, own.number.is_some(), chosen))
}

/// The question in the lines before its answers, and what it is about: the words between it and the answers, or else
/// those before it.
fn asked(before: &[&str]) -> (Option<String>, Option<String>) {
    let blocks: Vec<&[&str]> = before.split(|line| is_blank(line)).filter(|block| !block.is_empty()).collect();
    let is_question = |block: &&[&str]| block.iter().any(|line| line.trim_end().ends_with('?'));
    let at = blocks.iter().rposition(is_question).unwrap_or(blocks.len().saturating_sub(1));
    let Some(question) = blocks.get(at) else { return (None, None) };
    let words = |block: &[&str]| block.iter().map(|line| line.trim()).collect::<Vec<_>>().join(" ");
    let near = blocks.get(at + 1).or_else(|| blocks.get(at.checked_sub(1)?));
    let detail = near.filter(|block| block.len() <= LINES_OF_DETAIL).map(|block| words(block));
    (Some(words(question)), detail)
}

#[cfg(test)]
mod tests {
    use casterm_term::Key;

    use super::Question;

    fn keys(question: &Question, answer: usize) -> Vec<Key> {
        question.keys_to(answer).into_iter().map(|press| press.key).collect()
    }

    #[test]
    fn a_permission_is_answered_by_its_number() {
        // Claude Code 2.1
        let screen = "\
❯ run the shell command: touch b.txt

  Creating b.txt
  ⎿  $ touch b.txt && date > c.txt

────────────────────────────────────────
 Bash command
 Create b.txt and write current date to c.txt

╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌
 touch b.txt && date > c.txt
╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌

 Do you want to proceed?
 ❯ 1. Yes
   2. Yes, and don't ask again for touch b.txt
   3. No

 tab to amend · esc to cancel";
        let question = Question::read(screen).unwrap();
        assert_eq!(question.ask.question, "Do you want to proceed?");
        assert_eq!(question.ask.detail.as_deref(), Some("touch b.txt && date > c.txt"));
        assert_eq!(question.ask.answers, ["Yes", "Yes, and don't ask again for touch b.txt", "No"]);
        assert!(question.ask.is_yes_or_no());
        assert_eq!(keys(&question, 2), [Key::Digit3]);
    }

    #[test]
    fn an_answer_without_a_number_is_gone_to() {
        let screen = "\
 Trust this folder?

 /private/tmp/demo

 Files here can run code without asking.

   No, exit
 ❯ Yes, I trust this folder

 enter to confirm · esc to cancel";
        let question = Question::read(screen).unwrap();
        assert_eq!(question.ask.question, "Trust this folder?");
        assert_eq!(question.ask.detail.as_deref(), Some("/private/tmp/demo"));
        assert!(!question.ask.is_yes_or_no());
        assert_eq!((keys(&question, 0), keys(&question, 1)), (vec![Key::ArrowUp, Key::Enter], vec![Key::Enter]));

        // Castro and pi
        let screen = " Which flow?\n\n   Release\n → Hotfix\n   Neither\n\n ↑↓ navigate  enter select";
        let question = Question::read(screen).unwrap();
        assert_eq!(question.ask.answers, ["Release", "Hotfix", "Neither"]);
        assert_eq!(keys(&question, 2), [Key::ArrowDown, Key::Enter]);
    }

    #[test]
    fn answers_may_say_what_they_mean_and_have_a_frame() {
        let screen = "\
│ Which color?                       │
│                                    │
│ › 1. Red                           │
│      Like a rose                   │
│   2. Blue                          │
│      Like the sea                  │";
        let question = Question::read(screen).unwrap();
        assert_eq!((question.ask.question.as_str(), question.ask.detail), ("Which color?", None));
        assert_eq!(question.ask.answers, ["Red", "Blue"]);
    }

    #[test]
    fn an_edge_has_names_and_what_an_answer_looks_like_is_none() {
        // Castro's form, with what an answer looks like beside the answers, and in a narrow pane below its own.
        let wide = "\
 ● Asks  Storage, Answer

╭─ Storage  Answer  Send ─────────────────────────────────────── or just type ─╮
│                                                                              │
│ Where should the calls be kept?                                              │
│                                                                              │
│ ❯ 1. In memory  recommended        ▏ const limits = new Map<string, Limit>();│
│      As now. A restart forgets     ▏                                         │
│      them.                         ▏                                         │
│   2. In Redis                      ▏                                         │
│   3. Something else…               ▏                                         │
│                                                                              │
╰─ ↑↓ choose  ↵ pick  ⇥ add a note  esc stop ──────────────────────────────────╯
  harbor  main                                                         7.5k/300k";
        let question = Question::read(wide).unwrap();
        assert_eq!(question.ask.question, "Where should the calls be kept?");
        assert_eq!(question.ask.detail.as_deref(), Some("● Asks  Storage, Answer"));
        assert_eq!(question.ask.answers, ["In memory  recommended", "In Redis", "Something else…"]);
        assert_eq!(keys(&question, 1), [Key::Digit2]);

        let narrow = "\
╭─ Storage  Answer  Send ──────── or just type ─╮
│                                               │
│ Where should the calls be kept?               │
│                                               │
│ ❯ 1. In memory  recommended                   │
│      As now. A restart forgets them, and each │
│      server counts for itself.                │
│      ▏ const limits = new Map<                │
│      ▏     string, Limit>();                  │
│      ▏ const more = 1;                        │
│   2. In Redis                                 │
│                                               │
╰─ ↑↓ choose  ↵ pick  esc stop ─────────────────╯";
        let question = Question::read(narrow).unwrap();
        assert_eq!(
            (question.ask.answers.as_slice(), question.ask.detail),
            (["In memory  recommended".to_owned(), "In Redis".to_owned()].as_slice(), None)
        );
    }

    #[test]
    fn what_an_agent_said_is_no_question() {
        assert_eq!(Question::read("done\n\n❯ run the tests\n────\n  auto mode on"), None);
        assert_eq!(Question::read("❯ 4. Red\n  5. Blue"), None);
        // What it did, and a list that has more below it than how to choose.
        assert_eq!(Question::read("Editing\n\n● Update(src/main.rs)\n  ⎿  Updated"), None);
        let list = format!("The plan:\n\n● 1. Read\n  2. Write\n{}", "\nand so on".repeat(8));
        assert_eq!(Question::read(&list), None);
    }
}
