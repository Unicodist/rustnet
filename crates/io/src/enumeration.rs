//! Directory enumeration: `SearchOption`, `EnumerationOptions`, wildcard
//! matching and the lazy enumerator behind `Directory.Enumerate*`.

use crate::Path;
use crate::error::{self, Target};
use crate::file_system::FileAttributes;
use crate::path::{IGNORE_CASE, eq_ignore_case_char};
use rustnet_system::{Exception, Result};
use std::collections::VecDeque;
use std::fs;

/// `System.IO.SearchOption`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SearchOption {
    /// Only the given directory.
    #[default]
    TopDirectoryOnly,
    /// The directory and all its subdirectories.
    AllDirectories,
}

/// `System.IO.MatchType`: how wildcards in a search pattern are interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MatchType {
    /// `*` matches any run of characters and `?` exactly one.
    #[default]
    Simple,
    /// Classic Win32 (DOS) rules, which `Directory.GetFiles` uses: `*.*`
    /// matches every name, a trailing `.` matches names without an
    /// extension, and `?` may match nothing before a `.` or the end.
    Win32,
}

/// `System.IO.MatchCasing`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MatchCasing {
    /// Case-insensitive on Windows and macOS, case-sensitive elsewhere.
    #[default]
    PlatformDefault,
    /// Always case-sensitive.
    CaseSensitive,
    /// Always case-insensitive.
    CaseInsensitive,
}

/// `System.IO.EnumerationOptions`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumerationOptions {
    /// `RecurseSubdirectories` (default `false`).
    pub recurse_subdirectories: bool,
    /// `IgnoreInaccessible`: skip directories that cannot be opened instead
    /// of failing (default `true`).
    pub ignore_inaccessible: bool,
    /// `AttributesToSkip` (default `Hidden | System`).
    pub attributes_to_skip: FileAttributes,
    /// `MatchType` (default [`MatchType::Simple`]).
    pub match_type: MatchType,
    /// `MatchCasing` (default [`MatchCasing::PlatformDefault`]).
    pub match_casing: MatchCasing,
    /// `MaxRecursionDepth` (default unlimited).
    pub max_recursion_depth: u32,
    /// `ReturnSpecialDirectories`: also return `.` and `..` (default `false`).
    pub return_special_directories: bool,
    /// `BufferSize`: accepted for compatibility; the OS picks the size.
    pub buffer_size: usize,
}

impl Default for EnumerationOptions {
    fn default() -> Self {
        Self {
            recurse_subdirectories: false,
            ignore_inaccessible: true,
            attributes_to_skip: FileAttributes::HIDDEN | FileAttributes::SYSTEM,
            match_type: MatchType::Simple,
            match_casing: MatchCasing::PlatformDefault,
            max_recursion_depth: u32::MAX,
            return_special_directories: false,
            buffer_size: 0,
        }
    }
}

impl EnumerationOptions {
    /// `new EnumerationOptions()`
    pub fn new() -> Self {
        Self::default()
    }

    /// The options `Directory.GetFiles(path, pattern, SearchOption)` uses:
    /// Win32 matching, nothing skipped, errors not ignored.
    pub fn compatible(search_option: SearchOption) -> Self {
        Self {
            recurse_subdirectories: search_option == SearchOption::AllDirectories,
            ignore_inaccessible: false,
            attributes_to_skip: FileAttributes::from_bits(0),
            match_type: MatchType::Win32,
            ..Self::default()
        }
    }
}

/// Which entries an enumeration returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Files,
    Directories,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Literal(char),
    /// `*`
    Star,
    /// `?`
    Question,
    /// `<`: any run of characters that does not include the final `.`.
    DosStar,
    /// `>`: one character, or nothing before a `.` or the end.
    DosQm,
    /// `"`: a `.`, or nothing at the end.
    DosDot,
}

/// A compiled search pattern.
#[derive(Debug, Clone)]
pub(crate) struct Matcher {
    tokens: Vec<Token>,
    ignore_case: bool,
    match_all: bool,
}

impl Matcher {
    pub(crate) fn new(expression: &str, match_type: MatchType, casing: MatchCasing) -> Matcher {
        let ignore_case = match casing {
            MatchCasing::PlatformDefault => IGNORE_CASE,
            MatchCasing::CaseSensitive => false,
            MatchCasing::CaseInsensitive => true,
        };
        let expression = match match_type {
            MatchType::Win32 if expression.is_empty() || expression == "." || expression == "*.*" => "*",
            _ => expression,
        };
        let tokens = match match_type {
            MatchType::Simple => parse(expression, false),
            MatchType::Win32 => parse_win32(expression),
        };
        let match_all = tokens == [Token::Star];
        Matcher { tokens, ignore_case, match_all }
    }

    pub(crate) fn is_match(&self, name: &str) -> bool {
        if self.match_all {
            return true;
        }
        let name: Vec<char> = name.chars().collect();
        let last_dot = name.iter().rposition(|&c| c == '.');
        let n = self.tokens.len();
        let mut current = vec![false; n + 1];
        let mut next = vec![false; n + 1];
        current[0] = true;
        self.close(&mut current, &name, 0);
        for (i, &c) in name.iter().enumerate() {
            next.iter_mut().for_each(|s| *s = false);
            let mut any = false;
            for s in 0..n {
                if !current[s] {
                    continue;
                }
                let advance = match self.tokens[s] {
                    Token::Star => {
                        next[s] = true;
                        any = true;
                        None
                    }
                    Token::DosStar => {
                        if !(c == '.' && Some(i) == last_dot) {
                            next[s] = true;
                            any = true;
                        }
                        None
                    }
                    Token::Question => Some(s + 1),
                    Token::DosQm => (c != '.').then_some(s + 1),
                    Token::DosDot => (c == '.').then_some(s + 1),
                    Token::Literal(l) => {
                        let same = if self.ignore_case { eq_ignore_case_char(l, c) } else { l == c };
                        same.then_some(s + 1)
                    }
                };
                if let Some(t) = advance {
                    next[t] = true;
                    any = true;
                }
            }
            if !any {
                return false;
            }
            std::mem::swap(&mut current, &mut next);
            self.close(&mut current, &name, i + 1);
        }
        current[n]
    }

    /// Adds the states reachable without consuming a character at `pos`.
    fn close(&self, states: &mut [bool], name: &[char], pos: usize) {
        let at_end = pos == name.len();
        let at_dot = !at_end && name[pos] == '.';
        for s in 0..self.tokens.len() {
            if !states[s] {
                continue;
            }
            let skippable = match self.tokens[s] {
                Token::Star | Token::DosStar => true,
                Token::DosQm => at_end || at_dot,
                Token::DosDot => at_end,
                Token::Question | Token::Literal(_) => false,
            };
            if skippable {
                states[s + 1] = true;
            }
        }
    }
}

/// Parses `*`, `?` and `\` escapes (on Unix, where `\` is not a separator).
fn parse(expression: &str, extended: bool) -> Vec<Token> {
    let mut tokens = Vec::with_capacity(expression.len());
    let mut chars = expression.chars();
    while let Some(c) = chars.next() {
        let token = match c {
            '*' => Token::Star,
            '?' => Token::Question,
            '<' if extended => Token::DosStar,
            '>' if extended => Token::DosQm,
            '"' if extended => Token::DosDot,
            '\\' if !cfg!(windows) => match chars.next() {
                Some(escaped) => Token::Literal(escaped),
                None => Token::Literal('\\'),
            },
            c => Token::Literal(c),
        };
        // Collapse runs of `*`: they match the same thing.
        if token == Token::Star && tokens.last() == Some(&Token::Star) {
            continue;
        }
        tokens.push(token);
    }
    tokens
}

/// `FileSystemName.TranslateWin32Expression` followed by parsing.
fn parse_win32(expression: &str) -> Vec<Token> {
    if expression == "*" {
        return vec![Token::Star];
    }
    let chars: Vec<char> = expression.chars().collect();
    let mut tokens = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '.' => {
                if i >= 1 && i == chars.len() - 1 && chars[i - 1] == '*' {
                    // "*." at the end: names without an extension.
                    if let Some(last) = tokens.last_mut() {
                        *last = Token::DosStar;
                    }
                } else if i + 1 < chars.len() && (chars[i + 1] == '?' || chars[i + 1] == '*') {
                    tokens.push(Token::DosDot);
                } else {
                    tokens.push(Token::Literal('.'));
                }
            }
            '?' => tokens.push(Token::DosQm),
            '*' => {
                if tokens.last() != Some(&Token::Star) {
                    tokens.push(Token::Star);
                }
            }
            '\\' if !cfg!(windows) => {
                i += 1;
                tokens.push(Token::Literal(chars.get(i).copied().unwrap_or('\\')));
            }
            c => tokens.push(Token::Literal(c)),
        }
        i += 1;
    }
    tokens
}

/// Splits a directory part off the pattern (`"sub/*.txt"`) and validates
/// it, as .NET's `FileSystemEnumerableFactory.NormalizeInputs` does.
pub(crate) fn normalize_inputs(directory: &str, pattern: &str) -> Result<(String, String)> {
    if Path::is_path_rooted(pattern) {
        return Err(Exception::argument("searchPattern", "Second path fragment must not be a drive or UNC name."));
    }
    if pattern.contains('\0') {
        return Err(Exception::argument("searchPattern", "Null character in path."));
    }
    match Path::get_directory_name(pattern) {
        Some(dir) if !dir.is_empty() => {
            let file_part = Path::get_file_name(pattern).to_owned();
            Ok((Path::join(directory, &dir), file_part))
        }
        _ => Ok((directory.to_owned(), pattern.to_owned())),
    }
}

/// One entry found by the enumerator.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    /// The path, made of the directory as given plus the entry's name.
    pub(crate) path: String,
    pub(crate) is_directory: bool,
}

/// The lazy, breadth-first enumerator behind `Directory.Enumerate*`.
pub(crate) struct Enumerator {
    kind: Kind,
    matcher: Matcher,
    options: EnumerationOptions,
    pending: VecDeque<(String, u32)>,
    current: Option<(fs::ReadDir, String, u32)>,
    specials: Vec<Entry>,
}

impl Enumerator {
    /// Opens `directory` right away, so a missing directory fails here.
    pub(crate) fn new(directory: &str, pattern: &str, options: &EnumerationOptions, kind: Kind) -> Result<Enumerator> {
        error::validate_path(directory, "path")?;
        let (directory, pattern) = normalize_inputs(directory, pattern)?;
        let full = Path::get_full_path(&directory)?;
        let read_dir = fs::read_dir(&full).map_err(|e| error::map(e, &full, Target::Directory))?;
        let matcher = Matcher::new(&pattern, options.match_type, options.match_casing);
        let mut enumerator = Enumerator {
            kind,
            matcher,
            options: options.clone(),
            pending: VecDeque::new(),
            current: None,
            specials: Vec::new(),
        };
        enumerator.queue_specials(&directory);
        enumerator.current = Some((read_dir, directory, 0));
        Ok(enumerator)
    }

    fn queue_specials(&mut self, directory: &str) {
        if self.options.return_special_directories && self.kind != Kind::Files {
            for name in ["..", "."] {
                if self.matcher.is_match(name) {
                    self.specials.push(Entry { path: Path::join(directory, name), is_directory: true });
                }
            }
        }
    }

    fn skip_by_attributes(options: &EnumerationOptions, entry: &fs::DirEntry, name: &str) -> bool {
        let skip = options.attributes_to_skip;
        if skip.is_empty() {
            return false;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            let _ = name;
            entry.metadata().is_ok_and(|m| FileAttributes::from_bits(m.file_attributes()).intersects(skip))
        }
        #[cfg(not(windows))]
        {
            if skip.has_flag(FileAttributes::HIDDEN) && name.starts_with('.') {
                return true;
            }
            if skip.intersects(FileAttributes::READ_ONLY | FileAttributes::REPARSE_POINT) {
                let path = entry.path();
                let attributes =
                    crate::file_system::status(&path.to_string_lossy()).ok().flatten().map(|s| s.attributes);
                return attributes.is_some_and(|a| a.intersects(skip));
            }
            false
        }
    }
}

impl Enumerator {
    fn next_entry(&mut self) -> Option<Result<Entry>> {
        loop {
            if let Some(special) = self.specials.pop() {
                return Some(Ok(special));
            }
            let Some((read_dir, directory, depth)) = self.current.as_mut() else {
                let (next_dir, depth) = self.pending.pop_front()?;
                let full = match Path::get_full_path(&next_dir) {
                    Ok(f) => f,
                    Err(e) => return Some(Err(e)),
                };
                match fs::read_dir(&full) {
                    Ok(rd) => {
                        self.queue_specials(&next_dir);
                        self.current = Some((rd, next_dir, depth));
                    }
                    Err(e) => {
                        let ex = error::map(e, &full, Target::Directory);
                        if !self.options.ignore_inaccessible {
                            return Some(Err(ex));
                        }
                    }
                }
                continue;
            };
            let entry = match read_dir.next() {
                None => {
                    self.current = None;
                    continue;
                }
                Some(Err(e)) => {
                    if self.options.ignore_inaccessible {
                        continue;
                    }
                    let full = Path::get_full_path(directory).unwrap_or_else(|_| directory.clone());
                    return Some(Err(error::map(e, &full, Target::Directory)));
                }
                Some(Ok(entry)) => entry,
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let file_type = match entry.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };
            let is_symlink = file_type.is_symlink();
            let is_directory =
                file_type.is_dir() || (is_symlink && fs::metadata(entry.path()).is_ok_and(|m| m.is_dir()));
            if Self::skip_by_attributes(&self.options, &entry, &name) {
                continue;
            }
            let path = Path::join(directory, &name);
            let depth = *depth;
            if is_directory
                && !is_symlink
                && self.options.recurse_subdirectories
                && depth < self.options.max_recursion_depth
            {
                self.pending.push_back((path.clone(), depth + 1));
            }
            let wanted = match self.kind {
                Kind::Files => !is_directory,
                Kind::Directories => is_directory,
                Kind::Both => true,
            };
            if wanted && self.matcher.is_match(&name) {
                return Some(Ok(Entry { path, is_directory }));
            }
        }
    }
}

impl Iterator for Enumerator {
    type Item = Result<String>;

    fn next(&mut self) -> Option<Result<String>> {
        self.next_entry().map(|r| r.map(|e| e.path))
    }
}

impl std::iter::FusedIterator for Enumerator {}

/// `Directory.Enumerate*` results: full entries, for `DirectoryInfo`.
pub(crate) struct EntryEnumerator(pub(crate) Enumerator);

impl Iterator for EntryEnumerator {
    type Item = Result<Entry>;

    fn next(&mut self) -> Option<Result<Entry>> {
        self.0.next_entry()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win32(pattern: &str, name: &str) -> bool {
        Matcher::new(pattern, MatchType::Win32, MatchCasing::CaseSensitive).is_match(name)
    }

    fn simple(pattern: &str, name: &str) -> bool {
        Matcher::new(pattern, MatchType::Simple, MatchCasing::CaseSensitive).is_match(name)
    }

    #[test]
    fn simple_wildcards() {
        assert!(simple("*", "anything"));
        assert!(simple("*.txt", "a.txt"));
        assert!(!simple("*.txt", "a.txt2"));
        assert!(simple("a?c", "abc"));
        assert!(!simple("a?c", "ac"));
        assert!(simple("*a*b*", "xxaxxbxx"));
        assert!(!simple("*.*", "noext"));
        assert!(simple("", ""));
        assert!(!simple("", "a"));
    }

    #[test]
    fn win32_wildcards() {
        assert!(win32("*.*", "noext"));
        assert!(win32("*", "x.y"));
        assert!(win32(".", "x"));
        assert!(win32("*.", "noext"));
        assert!(!win32("*.", "has.ext"));
        assert!(win32("*.txt", "a.txt"));
        assert!(!win32("*.txt", "a.txt2"));
        assert!(win32("file?.txt", "file1.txt"));
        assert!(win32("file?.txt", "file.txt"));
        assert!(win32("a??", "a"));
        assert!(win32("a.*", "a"));
        assert!(win32("a.*", "a.b"));
        assert!(win32("a.?", "a"));
        assert!(!win32("a?b", "a.b"));
        assert!(win32("*.tar.gz", "x.tar.gz"));
    }

    #[test]
    fn casing() {
        let insensitive = Matcher::new("*.TXT", MatchType::Simple, MatchCasing::CaseInsensitive);
        assert!(insensitive.is_match("a.txt"));
        assert!(!simple("*.TXT", "a.txt"));
    }

    #[cfg(not(windows))]
    #[test]
    fn escapes_on_unix() {
        assert!(simple(r"a\*", "a*"));
        assert!(!simple(r"a\*", "ab"));
        assert!(win32(r"a\?", "a?"));
    }

    #[test]
    fn pattern_directories() {
        let (dir, pattern) = normalize_inputs("root", "sub/*.txt").unwrap();
        assert_eq!(dir, Path::join("root", "sub"));
        assert_eq!(pattern, "*.txt");
        assert!(normalize_inputs("root", "/abs/*").is_err());
    }
}
