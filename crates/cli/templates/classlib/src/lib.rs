//! The `{{crate_name}}` library.

use rustnet::prelude::*;

/// Returns the words in `text` longer than `min_length` characters,
/// shortest first.
pub fn long_words(text: &str, min_length: usize) -> List<String> {
    text.split_whitespace()
        .where_(|word| word.chars().count() > min_length)
        .order_by(|word| word.chars().count())
        .select(str::to_owned)
        .to_list()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_words_are_sorted_by_length() {
        let words = long_words("the quick brown fox jumps over everything", 4);
        assert_eq!(words, list!["quick".to_owned(), "brown".to_owned(), "jumps".to_owned(), "everything".to_owned()]);
    }
}
