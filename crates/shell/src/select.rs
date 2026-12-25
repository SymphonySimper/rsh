//! Which completions fit what has been typed.

use crate::complete::Item;

/// Items that start with the word, or else those that contain it.
pub fn select(items: Vec<Item>, word: &str) -> Vec<Item> {
    let word = word.to_lowercase();
    let starts = |item: &&Item| item.text.to_lowercase().starts_with(&word);
    let found: Vec<Item> = items.iter().filter(starts).cloned().collect();
    if !found.is_empty() {
        return found;
    }
    // `--` alone starts many options, so this is only for a real word.
    let contains = |item: &Item| item.text.to_lowercase().contains(&word);
    items.into_iter().filter(contains).collect()
}
