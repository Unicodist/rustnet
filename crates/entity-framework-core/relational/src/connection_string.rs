//! The `key=value;key=value` syntax of `DbConnectionStringBuilder`.

use rustnet_system::{Exception, Result};

/// Splits a connection string into its keywords and values, in order.
///
/// Values with `;` or spaces at an end are quoted with `'` or `"`, and a
/// quote inside is doubled. `==` in a keyword stands for `=`. Keywords without
/// a value are left out.
pub fn parse_connection_string(connection_string: &str) -> Result<Vec<(String, String)>> {
    let error = |position: usize| {
        Exception::argument(
            "connection_string",
            format!(
                "Format of the initialization string does not conform to specification starting at index {position}."
            ),
        )
    };
    let mut result = Vec::new();
    let mut chars = connection_string.char_indices().peekable();
    loop {
        while chars.next_if(|(_, c)| c.is_whitespace() || *c == ';').is_some() {}
        let Some(&(start, _)) = chars.peek() else { return Ok(result) };

        let mut keyword = String::new();
        loop {
            match chars.next() {
                None | Some((_, '\0')) => return Err(error(start)),
                Some((_, '=')) => {
                    if chars.next_if(|(_, c)| *c == '=').is_none() {
                        break;
                    }
                    keyword.push('=');
                }
                Some((_, c)) => keyword.push(c),
            }
        }
        let keyword = keyword.trim();
        if keyword.is_empty() {
            return Err(error(start));
        }

        while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
        let mut value = String::new();
        if let Some((_, quote)) = chars.next_if(|(_, c)| matches!(c, '\'' | '"')) {
            loop {
                match chars.next() {
                    None | Some((_, '\0')) => return Err(error(start)),
                    Some((_, c)) if c == quote => {
                        if chars.next_if(|(_, c)| *c == quote).is_none() {
                            break;
                        }
                        value.push(quote);
                    }
                    Some((_, c)) => value.push(c),
                }
            }
            while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
            if chars.next().is_some_and(|(_, c)| c != ';') {
                return Err(error(start));
            }
        } else {
            for (_, c) in chars.by_ref() {
                match c {
                    ';' => break,
                    '\0' => return Err(error(start)),
                    _ => value.push(c),
                }
            }
            value.truncate(value.trim_end().len());
            if value.is_empty() {
                continue;
            }
        }
        result.push((keyword.to_owned(), value));
    }
}

/// Appends `keyword=value` to a connection string, quoted if necessary.
pub fn append_connection_string(connection_string: &mut String, keyword: &str, value: &str) {
    if !connection_string.is_empty() {
        connection_string.push(';');
    }
    connection_string.push_str(&keyword.replace('=', "=="));
    connection_string.push('=');
    // ConnectionStringQuoteValueRegex. A `=` at the start would be read as a
    // part of the keyword.
    let needs_quotes = |c: char| matches!(c, ';' | '\'' | '"' | '=') || c.is_whitespace() || c.is_control();
    let is_plain = !value.is_empty() && !value.contains(needs_quotes);
    if is_plain {
        connection_string.push_str(value);
    } else if value.contains('"') && !value.contains('\'') {
        connection_string.push('\'');
        connection_string.push_str(value);
        connection_string.push('\'');
    } else {
        connection_string.push('"');
        connection_string.push_str(&value.replace('"', "\"\""));
        connection_string.push('"');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Vec<(String, String)> {
        parse_connection_string(text).unwrap()
    }

    fn pair(keyword: &str, value: &str) -> (String, String) {
        (keyword.to_owned(), value.to_owned())
    }

    #[test]
    fn values() {
        assert_eq!(parse(""), []);
        assert_eq!(
            parse(" Data Source = my file.db ;; Mode=ReadOnly;"),
            [pair("Data Source", "my file.db"), pair("Mode", "ReadOnly")]
        );
        assert_eq!(parse("a='x;y''z';b=\" \"\"q\"\" \""), [pair("a", "x;y'z"), pair("b", " \"q\" ")]);
        assert_eq!(parse("a==b=c=d;e=;f=''"), [pair("a=b", "c=d"), pair("f", "")]);
    }

    #[test]
    fn mistakes() {
        for (text, position) in [("blogs.db", 0), ("a=1; =2", 5), ("a='x", 0), ("a='x'y", 0)] {
            let error = parse_connection_string(text).unwrap_err();
            assert!(error.message().contains(&format!("starting at index {position}.")), "{text}: {error}");
        }
    }

    #[test]
    fn round_trips() {
        for value in ["x", "", "=x", "a b", " x", "a;b", "it's", "\"q\"", "it's \"q\";"] {
            let mut text = String::new();
            append_connection_string(&mut text, "a=b", value);
            append_connection_string(&mut text, "c", "d");
            assert_eq!(parse(&text), [pair("a=b", value), pair("c", "d")], "{text}");
        }
    }
}
