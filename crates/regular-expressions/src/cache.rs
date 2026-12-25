//! The patterns the static methods of `Regex` used last, like
//! `Regex.Cache.cs`.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use rustnet_system::Result;

use crate::{Regex, RegexOptions};

/// .NET's default for `Regex.CacheSize`.
const DEFAULT_SIZE: usize = 15;

struct Entry {
    regex: Regex,
    last_used: u64,
}

struct Cache {
    /// By pattern; one entry for each set of options.
    entries: HashMap<String, Vec<Entry>>,
    count: usize,
    size: usize,
    clock: u64,
}

static CACHE: LazyLock<Mutex<Cache>> =
    LazyLock::new(|| Mutex::new(Cache { entries: HashMap::new(), count: 0, size: DEFAULT_SIZE, clock: 0 }));

fn cache() -> MutexGuard<'static, Cache> {
    // The cache is complete between any two of its changes.
    CACHE.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Cache {
    fn get(&mut self, pattern: &str, options: RegexOptions) -> Option<Regex> {
        self.clock += 1;
        let entry = self.entries.get_mut(pattern)?.iter_mut().find(|entry| entry.regex.options() == options)?;
        entry.last_used = self.clock;
        Some(entry.regex.clone())
    }

    fn insert(&mut self, pattern: &str, regex: Regex) {
        if self.size == 0 || self.get(pattern, regex.options()).is_some() {
            return;
        }
        self.trim(self.size - 1);
        let last_used = self.clock;
        self.entries.entry(pattern.to_owned()).or_default().push(Entry { regex, last_used });
        self.count += 1;
    }

    /// Drops the entries used longest ago.
    fn trim(&mut self, size: usize) {
        let excess = self.count.saturating_sub(size);
        if excess == 0 {
            return;
        }
        let mut ages: Vec<u64> = self.entries.values().flatten().map(|entry| entry.last_used).collect();
        ages.sort_unstable();
        let newest_dropped = ages[excess - 1];
        self.entries.retain(|_, entries| {
            entries.retain(|entry| entry.last_used > newest_dropped);
            !entries.is_empty()
        });
        self.count = self.entries.values().map(Vec::len).sum();
    }
}

pub(crate) fn get_or_add(pattern: &str, options: RegexOptions) -> Result<Regex> {
    if let Some(regex) = cache().get(pattern, options) {
        return Ok(regex);
    }
    let regex = Regex::with_options(pattern, options)?;
    cache().insert(pattern, regex.clone());
    Ok(regex)
}

pub(crate) fn size() -> usize {
    cache().size
}

pub(crate) fn set_size(size: usize) {
    let mut cache = cache();
    cache.size = size;
    cache.trim(size);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_the_pattern_used_longest_ago() {
        let mut cache = Cache { entries: HashMap::new(), count: 0, size: 2, clock: 0 };
        let add = |cache: &mut Cache, pattern: &str, options| {
            cache.insert(pattern, Regex::with_options(pattern, options).unwrap());
        };
        add(&mut cache, "a", RegexOptions::NONE);
        add(&mut cache, "a", RegexOptions::IGNORE_CASE);
        assert_eq!(cache.count, 2);
        assert!(cache.get("a", RegexOptions::NONE).is_some());
        add(&mut cache, "b", RegexOptions::NONE);
        assert_eq!(cache.count, 2);
        assert!(cache.get("a", RegexOptions::IGNORE_CASE).is_none());
        assert!(cache.get("a", RegexOptions::NONE).is_some());
        assert!(cache.get("b", RegexOptions::NONE).is_some());
        cache.trim(0);
        assert!(cache.entries.is_empty());
    }
}
