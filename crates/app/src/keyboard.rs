//! What the keys of a US keyboard type, after which the window names its keys whatever the user's layout.

/// The keys that are no letters, without Shift and with it.
const PLAIN: &str = "`1234567890-=[]\\;',./";
const SHIFTED: &str = "~!@#$%^&*()_+{}|:\"<>?";

/// What the key with a character on it types without Shift and with it.
pub fn types(character: char) -> Option<(char, char)> {
    if character.is_ascii_alphabetic() {
        return Some((character.to_ascii_lowercase(), character.to_ascii_uppercase()));
    }
    PLAIN.chars().zip(SHIFTED.chars()).find(|(plain, shifted)| character == *plain || character == *shifted)
}

/// The one character of a text that has no more.
pub fn single(text: &str) -> Option<char> {
    let mut characters = text.chars();
    characters.next().filter(|_| characters.next().is_none())
}
