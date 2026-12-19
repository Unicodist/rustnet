//! `ConfigurationPath`.

/// `ConfigurationPath`: helpers for the `:`-delimited keys that address
/// hierarchical configuration (`"Logging:LogLevel:Default"`).
pub struct ConfigurationPath;

impl ConfigurationPath {
    /// `ConfigurationPath.KeyDelimiter`
    pub const KEY_DELIMITER: &'static str = ":";

    /// `Combine(pathSegments)`: joins segments with [`KEY_DELIMITER`](Self::KEY_DELIMITER).
    ///
    /// ```
    /// use rustnet_extensions_configuration_abstractions::ConfigurationPath;
    /// assert_eq!(ConfigurationPath::combine(["Logging", "LogLevel", "Default"]), "Logging:LogLevel:Default");
    /// ```
    pub fn combine<I, S>(segments: I) -> String
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut out = String::new();
        for (i, s) in segments.into_iter().enumerate() {
            if i > 0 {
                out.push_str(Self::KEY_DELIMITER);
            }
            out.push_str(s.as_ref());
        }
        out
    }

    /// `GetSectionKey(path)`: the last segment (`"a:b:c"` → `"c"`).
    pub fn get_section_key(path: &str) -> &str {
        match path.rfind(':') {
            Some(i) => &path[i + 1..],
            None => path,
        }
    }

    /// `GetParentPath(path)`: everything before the last segment, or `None`
    /// for a top-level key (`"a:b:c"` → `Some("a:b")`).
    pub fn get_parent_path(path: &str) -> Option<&str> {
        path.rfind(':').map(|i| &path[..i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert_eq!(ConfigurationPath::combine(["a"]), "a");
        assert_eq!(ConfigurationPath::combine(Vec::<String>::new()), "");
        assert_eq!(ConfigurationPath::combine(["a", "", "b"]), "a::b");
        assert_eq!(ConfigurationPath::get_section_key("a:b:c"), "c");
        assert_eq!(ConfigurationPath::get_section_key("abc"), "abc");
        assert_eq!(ConfigurationPath::get_section_key("a:"), "");
        assert_eq!(ConfigurationPath::get_parent_path("a:b:c"), Some("a:b"));
        assert_eq!(ConfigurationPath::get_parent_path("a"), None);
    }
}
