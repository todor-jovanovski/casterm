//! A page as agents read it, a line for each thing on it under what holds it: what of it has some words, and what
//! changed in it.

use std::collections::{BTreeSet, HashMap};

/// What is different in a page.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Nothing,
    /// The lines that are new or different, marked with a plus, with what holds them, and then what is gone.
    Some(String),
    /// So much that the whole page says it better.
    Most,
}

/// How much of a page may be new before the whole of it reads better.
const MOST: f32 = 0.5;
/// Lines that are gone, as many as are told.
const GONE: usize = 12;
/// Places with some words, as many as are shown.
const FOUND: usize = 40;

/// What changed from one look at a page to the next.
pub fn change(before: &str, after: &str) -> Change {
    let (old, new): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    // A line that only moved, as when something comes before it, is no change.
    let (gone, added) = (lacking(&old, &new), lacking(&new, &old));
    let still: BTreeSet<&str> = new.iter().filter_map(|line| reference(line)).collect();
    let holders = holders(&old);
    let gone = gone.iter().filter(|line| {
        let stays = reference(old[**line]).is_some_and(|it| still.contains(it));
        !stays && !holders[**line].is_some_and(|holder| gone.contains(&holder))
    });
    let gone: Vec<&str> = gone.map(|line| old[*line].trim_start()).collect();
    if added.is_empty() && gone.is_empty() {
        return Change::Nothing;
    }
    if added.len() as f32 > new.len() as f32 * MOST {
        return Change::Most;
    }
    let mut lines = with_holders(&new, &added, |line| if added.contains(&line) { "+ " } else { "  " });
    lines.extend(gone.iter().take(GONE).map(|line| format!("gone: {line}")));
    if gone.len() > GONE {
        lines.push(format!("and {} more are gone", gone.len() - GONE));
    }
    Change::Some(lines.join("\n"))
}

/// The lines with some words, in whatever case, with what holds them and what they hold.
pub fn find(page: &str, words: &str) -> Option<String> {
    let lines: Vec<&str> = page.lines().collect();
    let words = words.to_lowercase();
    let found = (0..lines.len()).filter(|line| lines[*line].to_lowercase().contains(&words));
    let mut shown = BTreeSet::new();
    for line in found.take(FOUND) {
        let held = lines[line + 1..].iter().take_while(|it| indent(it) > indent(lines[line])).count();
        shown.extend(line..=line + held);
    }
    (!shown.is_empty()).then(|| with_holders(&lines, &shown, |_| "").join("\n"))
}

/// As much of a page as fits in an answer, with a word on what is left out.
pub fn cut(page: &str, most: usize) -> String {
    if page.len() <= most {
        return page.to_owned();
    }
    let end = page[..page.floor_char_boundary(most)].rfind('\n').unwrap_or(0);
    let more = page[end..].lines().filter(|line| !line.is_empty()).count();
    format!("{}\n… and {more} more lines, which `look` shows with `find` or for one `ref`", &page[..end])
}

/// The lines of the first that the second has not, by their numbers.
fn lacking(lines: &[&str], others: &[&str]) -> BTreeSet<usize> {
    let mut there: HashMap<String, usize> = HashMap::new();
    others.iter().for_each(|line| *there.entry(compared(line)).or_default() += 1);
    let mut lacks = |line: &str| match there.get_mut(&compared(line)) {
        Some(left) if *left > 0 => {
            *left -= 1;
            false
        }
        _ => true,
    };
    (0..lines.len()).filter(|line| lacks(lines[*line])).collect()
}

/// A line without the mark of what has the focus, which moves with everything one does.
fn compared(line: &str) -> String {
    line.replace(" [focused]", "")
}

fn reference(line: &str) -> Option<&str> {
    let start = line.find("[ref=")? + "[ref=".len();
    line[start..].split(']').next()
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The line each line is held by.
fn holders(lines: &[&str]) -> Vec<Option<usize>> {
    let mut open: Vec<usize> = Vec::new();
    let mut holders = Vec::with_capacity(lines.len());
    for (number, line) in lines.iter().enumerate() {
        while open.last().is_some_and(|last| indent(lines[*last]) >= indent(line)) {
            open.pop();
        }
        holders.push(open.last().copied());
        open.push(number);
    }
    holders
}

/// Some lines and whatever holds them, in their order.
fn with_holders(lines: &[&str], wanted: &BTreeSet<usize>, mark: impl Fn(usize) -> &'static str) -> Vec<String> {
    let holders = holders(lines);
    let mut shown = BTreeSet::new();
    for line in wanted {
        let mut next = Some(*line);
        while let Some(line) = next.filter(|line| shown.insert(*line)) {
            next = holders[line];
        }
    }
    shown.into_iter().map(|line| format!("{}{}", mark(line), lines[line])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOP: &str = "\
- heading \"Shop\" [level=1]
- form \"Login\" [ref=e1]:
  - textbox \"Email\" [ref=e2]
  - button \"Sign in\" [ref=e3]
- list:
  - listitem: Shoes
- text: Loading
- button \"More\" [ref=e4]
- text: Imprint";

    #[test]
    fn a_change_is_shown_with_what_holds_it_and_what_only_moved_is_none() {
        let after = SHOP
            .replace("[ref=e2]", "[focused] [ref=e2]: me@x.io")
            .replace("- text: Loading\n", "")
            .replace("- heading", "- text: Welcome\n- heading");
        let Change::Some(change) = change(SHOP, &after) else { panic!("something changed") };
        assert_eq!(
            change,
            "+ - text: Welcome\n  - form \"Login\" [ref=e1]:\n+   - textbox \"Email\" [focused] [ref=e2]: me@x.io\n\
             gone: - text: Loading"
        );
    }

    #[test]
    fn a_page_that_is_the_same_or_another_is_no_change_of_some_lines() {
        assert_eq!(change(SHOP, &SHOP.replace("\"More\"", "\"More\" [focused]")), Change::Nothing);
        assert_eq!(change(SHOP, "- heading \"Thanks\"\n- link \"Home\" [ref=e9]"), Change::Most);
        assert_eq!(change("", ""), Change::Nothing);
    }

    #[test]
    fn words_are_found_with_what_holds_them_and_what_they_hold() {
        let found = find(SHOP, "sign IN").unwrap();
        assert_eq!(found, "- form \"Login\" [ref=e1]:\n  - button \"Sign in\" [ref=e3]");
        assert_eq!(find(SHOP, "list").unwrap(), "- list:\n  - listitem: Shoes");
        assert_eq!(find(SHOP, "nowhere"), None);
    }

    #[test]
    fn a_long_page_is_cut_after_a_whole_line() {
        assert_eq!(cut(SHOP, 10_000), SHOP);
        let cut = cut(SHOP, 40);
        assert!(cut.starts_with("- heading \"Shop\" [level=1]\n… and 8 more lines"), "{cut}");
    }
}
