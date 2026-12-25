//! Which completions fit what has been typed.

use nucleo_matcher::pattern::{Atom, AtomKind, CaseMatching, Normalization};
use nucleo_matcher::{Config, Matcher};

use crate::complete::Item;

/// Items that fit exactly, or else those that have its letters.
pub fn select(items: Vec<Item>, word: &str) -> Vec<Item> {
    let found = exact(&items, word);
    if found.is_empty() {
        return loose(items, word);
    }
    found
}

/// Items that start with the word, or else those that contain it.
pub fn exact(items: &[Item], word: &str) -> Vec<Item> {
    let word = word.to_lowercase();
    let starts = |item: &&Item| item.text.to_lowercase().starts_with(&word);
    let found: Vec<Item> = items.iter().filter(starts).cloned().collect();
    if !found.is_empty() {
        return found;
    }
    // `--` alone starts many options, so this is only for a real word.
    let contains = |item: &&Item| item.text.to_lowercase().contains(&word);
    items.iter().filter(contains).cloned().collect()
}

/// Items that have the letters of the word in this order, as in the finder:
/// `nts` fits `notes.txt`. The best comes first.
pub fn loose(items: Vec<Item>, word: &str) -> Vec<Item> {
    let mut matcher = Matcher::new(Config::DEFAULT);
    let (case, letters) = (CaseMatching::Ignore, Normalization::Smart);
    let word = Atom::new(word, case, letters, AtomKind::Fuzzy, false);
    let found = word.match_list(items, &mut matcher).into_iter();
    found.map(|(item, _)| item).collect()
}

impl AsRef<str> for Item {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_a_closer_match() {
        let find = |word: &str| {
            let names = [
                "src/",
                "notes.txt",
                "nuts-and-tests",
                "Cargo.toml",
                "--version",
            ];
            let items = names.iter().map(|name| Item::new(name, "")).collect();
            let found: Vec<Item> = select(items, word);
            found.into_iter().map(|item| item.text).collect::<Vec<_>>()
        };
        assert_eq!(find("no"), ["notes.txt"]);
        assert_eq!(find("TXT"), ["notes.txt"]);
        assert_eq!(find("nts"), ["nuts-and-tests", "notes.txt"]);
        assert_eq!(find("ctoml"), ["Cargo.toml"]);
        assert_eq!(find("--vrs"), ["--version"]);
        assert_eq!(find("nz"), [""; 0]);
    }
}
