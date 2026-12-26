//! What the driver must know about SQL that the application has written.

/// The words, `.` and `;` of SQL, and the texts and names with their quotes.
fn tokens(sql: &str) -> impl Iterator<Item = &str> {
    let mut rest = sql;
    std::iter::from_fn(move || {
        loop {
            rest = rest.trim_start();
            let first = rest.chars().next()?;
            let length = match first {
                '\'' | '"' | '`' | '[' => {
                    let end = if first == '[' { ']' } else { first };
                    let (quoted, after) = rest.split_at(rest[1..].find(end).map_or(rest.len(), |i| i + 2));
                    rest = after;
                    return Some(quoted);
                }
                '-' if rest.starts_with("--") => rest.find('\n'),
                '/' if rest.starts_with("/*") => rest[2..].find("*/").map(|i| i + 4),
                c if c.is_alphanumeric() || c == '_' => {
                    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
                    let (word, after) = rest.split_at(rest.find(|c| !is_word(c)).unwrap_or(rest.len()));
                    rest = after;
                    return Some(word);
                }
                _ => {
                    let (symbol, after) = rest.split_at(first.len_utf8());
                    rest = after;
                    if matches!(first, '.' | ';') {
                        return Some(symbol);
                    }
                    continue;
                }
            };
            rest = &rest[length.unwrap_or(rest.len())..];
        }
    })
}

/// Whether it can have more than one statement, or none.
pub(crate) fn is_script(sql: &str) -> bool {
    let sql = sql.trim_start();
    // `;` in a text is rare, and running it as a script works too.
    let end = sql.trim_end_matches(|c: char| c == ';' || c.is_whitespace());
    end.contains(';') || end.is_empty() || sql.starts_with("--") || sql.starts_with("/*")
}

/// Whether it can change something that stays with the connection, which then
/// must not be used again: settings, attached databases, temporary tables.
pub(crate) fn changes_connection(sql: &str) -> bool {
    let mut previous = ";";
    let mut is_temporary = false;
    for token in tokens(sql) {
        let is = |word: &str| token.eq_ignore_ascii_case(word);
        let changes = match previous {
            ";" => is("PRAGMA") || is("ATTACH") || is("DETACH"),
            _ => previous.eq_ignore_ascii_case("CREATE") && (is("TEMP") || is("TEMPORARY")),
        };
        // `temp.name`. SQLite takes the name of the schema in all kinds of quotes.
        if changes || is_temporary && token == "." {
            return true;
        }
        let name = token.trim_matches(['\'', '"', '`', '[', ']']);
        is_temporary = name.eq_ignore_ascii_case("temp");
        previous = token;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_scripts() {
        for sql in ["", " ;", "-- a", "/* a */ SELECT 1", "SELECT 1; SELECT 2", "SELECT ';' "] {
            assert!(is_script(sql), "{sql}");
        }
        for sql in ["SELECT 1", " SELECT 1 ; \n", "SELECT 1 -- a"] {
            assert!(!is_script(sql), "{sql}");
        }
    }

    #[test]
    fn finds_what_stays_with_the_connection() {
        for sql in [
            "PRAGMA foreign_keys = 0",
            "SELECT 1; pragma x",
            "/* a */ ATTACH 'a' AS b",
            "-- a\nDETACH b",
            "create temp table a (b)",
            "CREATE TEMPORARY VIEW a AS SELECT 1",
            "CREATE TABLE temp.a (b)",
            "CREATE TABLE \"temp\".\"a\" (b)",
            "CREATE TABLE [Temp] . a (b)",
            "CREATE TABLE `temp`.a (b)",
            "CREATE TABLE 'temp'.a (b)",
            "SELECT 'it''s'; PRAGMA x",
        ] {
            assert!(changes_connection(sql), "{sql}");
        }
        for sql in [
            "SELECT temp FROM weather",
            "SELECT 'PRAGMA', \"ATTACH\", [DETACH] FROM a -- ; PRAGMA",
            "SELECT * FROM pragma_table_info('a')",
            "UPDATE é SET temp = ';PRAGMA' /* ; ATTACH",
            "SELECT 'not closed",
        ] {
            assert!(!changes_connection(sql), "{sql}");
        }
    }
}
