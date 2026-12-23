//! A fixture for the extension's tests.

/// Adds the lengths of the names.
pub fn total_length(names: &[String]) -> usize {
    names.iter().map(|n| n.len()).sum()
}

#[cfg(test)]
mod tests {
    #[test]
    fn adds_lengths() {
        assert_eq!(super::total_length(&["ab".into(), "c".into()]), 3);
    }
}
