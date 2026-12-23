//! Matching what people type against names: every letter in order, better the closer they are together and the more of
//! them start a word.

/// How well a query matches a text, or `None` when it does not. Case only counts when the query has capitals.
pub fn score(query: &str, text: &str) -> Option<i32> {
    let exact = query.chars().any(char::is_uppercase);
    let same = |a: char, b: char| {
        if exact { a == b } else { a.eq_ignore_ascii_case(&b) || a.to_lowercase().eq(b.to_lowercase()) }
    };
    let letters: Vec<char> = text.chars().collect();
    let wanted: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).collect();
    // From the end, so that a file's name counts before its folders.
    let mut at = letters.len();
    let mut total = 0;
    let mut last = None;
    for &letter in wanted.iter().rev() {
        let mut found = None;
        for index in (0..at).rev() {
            if !same(letter, letters[index]) {
                continue;
            }
            let joined = last == Some(index + 1);
            let starts = starts_word(&letters, index);
            let points = if joined { 12 } else { 0 } + if starts { 10 } else { 0 };
            // The nearest match wins unless a later one starts a word or joins the last.
            if found.is_none_or(|(_, best)| points > best) {
                found = Some((index, points));
            }
            if joined || starts || at - index > 40 {
                break;
            }
        }
        let (index, points) = found?;
        total += points + 1;
        at = index;
        last = Some(index);
    }
    // Of two that match alike, the shorter is meant.
    Some(total * 8 - letters.len().min(200) as i32 / 4)
}

fn starts_word(letters: &[char], index: usize) -> bool {
    let Some(before) = index.checked_sub(1).map(|before| letters[before]) else { return true };
    !before.is_alphanumeric() || before.is_lowercase() && letters[index].is_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn best<'a>(query: &str, texts: &[&'a str]) -> &'a str {
        texts.iter().max_by_key(|text| score(query, text).unwrap_or(i32::MIN)).unwrap()
    }

    #[test]
    fn names_and_word_starts_win() {
        assert_eq!(score("xyz", "main.rs"), None);
        assert_eq!(best("main", &["src/domain/index.rs", "src/main.rs", "main/other/file.txt"]), "src/main.rs");
        assert_eq!(best("tb", &["src/table.rs", "src/tab_bar.rs"]), "src/tab_bar.rs");
        assert_eq!(best("gtf", &["Go to file", "Get the fork of it"]), "Go to file");
    }
}
