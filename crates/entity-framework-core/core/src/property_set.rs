//! A set of property indexes.

/// The properties of an entity that have changed, by index.
#[derive(Debug, Clone, Default)]
pub struct PropertySet {
    low: u64,
    // Only allocated for entities with more than 64 properties.
    high: Vec<u64>,
}

impl PropertySet {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a property.
    pub fn insert(&mut self, index: usize) {
        if index < 64 {
            self.low |= 1 << index;
        } else {
            let word = index / 64 - 1;
            if self.high.len() <= word {
                self.high.resize(word + 1, 0);
            }
            self.high[word] |= 1 << (index % 64);
        }
    }

    /// Removes a property.
    pub fn remove(&mut self, index: usize) {
        if index < 64 {
            self.low &= !(1 << index);
        } else if let Some(word) = self.high.get_mut(index / 64 - 1) {
            *word &= !(1 << (index % 64));
        }
    }

    /// Whether the property is in the set.
    pub fn contains(&self, index: usize) -> bool {
        let word = if index < 64 { self.low } else { self.high.get(index / 64 - 1).copied().unwrap_or(0) };
        word & (1 << (index % 64)) != 0
    }

    /// Whether no property is in the set.
    pub fn is_empty(&self) -> bool {
        self.low == 0 && self.high.iter().all(|w| *w == 0)
    }

    /// Empties the set.
    pub fn clear(&mut self) {
        self.low = 0;
        self.high.clear();
    }

    /// The indexes in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        std::iter::once(self.low).chain(self.high.iter().copied()).enumerate().flat_map(|(i, mut word)| {
            std::iter::from_fn(move || {
                if word == 0 {
                    return None;
                }
                let bit = word.trailing_zeros() as usize;
                word &= word - 1;
                Some(i * 64 + bit)
            })
        })
    }
}

impl PartialEq for PropertySet {
    fn eq(&self, other: &Self) -> bool {
        // `high` can have trailing zeros, so compare the contents.
        self.iter().eq(other.iter())
    }
}

impl Eq for PropertySet {}

impl FromIterator<usize> for PropertySet {
    fn from_iter<I: IntoIterator<Item = usize>>(iter: I) -> Self {
        let mut set = Self::new();
        iter.into_iter().for_each(|i| set.insert(i));
        set
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn behaves_like_a_set() {
        let mut set: PropertySet = [0, 63, 64, 130].into_iter().collect();
        assert_eq!(set.iter().collect::<Vec<_>>(), [0, 63, 64, 130]);
        assert!(set.contains(130) && !set.contains(129) && !set.contains(1000));
        for i in [0, 63, 64, 130, 1000] {
            set.remove(i);
        }
        assert!(set.is_empty());
        assert_eq!(set, PropertySet::new());
        set.insert(70);
        set.clear();
        assert!(set.is_empty());
    }
}
