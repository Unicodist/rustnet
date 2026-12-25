//! Compares the crate with what .NET 10 answers. `dotnet_cases.txt` has one
//! case a line, with tabs between:
//!
//! * options, pattern and input; then either an error, or the group names,
//!   all matches, the match from the middle, the match in a part of the
//!   text, a replacement and the split text.
//! * `R`, pattern, input, replacement, options, count and startat; then what
//!   `Replace`, `Match.Result` and `Split` return.
//! * `S` and a text; then the text escaped. `U` for unescaped.
//!
//! Some cases come from .NET's own tests, the others are random. Cases where
//! .NET 10 is wrong are left out: `\W+\B` and `\D+\B` never go back to a
//! shorter match, `(?>\D*){0,2} ` doesn't try no iterations, `(?>a+?b)c` skips places
//! where a match could start, and an empty
//! iteration of `(a*)+?` upsets the groups around it, and `Split` takes the
//! wrong groups when the pattern skips group numbers.

use std::fmt::Write;

use rustnet_system::Exception;

use crate::{Match, Regex, RegexExceptionExt, RegexOptions};

fn unescape(text: &str) -> String {
    let mut result = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            result.push(c);
            continue;
        }
        result.push(match chars.next().unwrap() {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'u' => {
                let code: String = chars.by_ref().take(4).collect();
                char::from_u32(u32::from_str_radix(&code, 16).unwrap()).unwrap()
            }
            c => c,
        });
    }
    result
}

fn escape(text: &str) -> String {
    let mut result = String::new();
    for c in text.chars() {
        match c {
            '\n' => result.push_str("\\n"),
            '\r' => result.push_str("\\r"),
            '\t' => result.push_str("\\t"),
            '\\' => result.push_str("\\\\"),
            '\0'..='\x1f' | '\x7f' | '\u{85}' | '\u{2028}' | '\u{2029}' => {
                write!(result, "\\u{:04X}", c as u32).unwrap();
            }
            c => result.push(c),
        }
    }
    result
}

/// Every capture of every group of `m`, as far as .NET lists them: it counts
/// from 0 even if the pattern skips group numbers.
fn describe(m: &Match<'_>) -> String {
    if !m.success() {
        return "-".into();
    }
    let groups = (0..m.groups().count()).map(|number| {
        let captures = m.groups().get(number).map_or(&[][..], |group| group.captures());
        captures.iter().map(|c| format!("{}+{}", c.index(), c.length())).collect::<Vec<_>>().join(",")
    });
    groups.collect::<Vec<_>>().join(";")
}

fn offset(text: &str, chars: usize) -> usize {
    text.char_indices().nth(chars).map_or(text.len(), |(index, _)| index)
}

fn describe_error(error: &Exception, pattern: &str) -> String {
    let Some(kind) = error.regex_parse_error() else {
        return format!("A {}", escape(&error.message()));
    };
    // .NET's message counts the `char`s.
    let offset = error.regex_parse_offset().unwrap();
    let chars = pattern[..offset].chars().count();
    let message = error.message().replace(&format!("' at offset {offset}. "), &format!("' at offset {chars}. "));
    format!("E {kind:?} {offset} {}", escape(&message))
}

fn replace(fields: &[String]) -> String {
    let [_, pattern, input, replacement, options, count, startat] = fields else { unreachable!() };
    let regex = Regex::with_options(pattern, RegexOptions::from_bits(options.parse().unwrap())).unwrap();
    let count = count.parse().unwrap();
    let startat = offset(input, startat.parse().unwrap());
    let replaced = match regex.replace_count_at(input, replacement, count, startat) {
        Ok(replaced) => replaced,
        Err(error) => return describe_error(&error, replacement),
    };
    let m = regex.match_(input).unwrap();
    let result = if m.success() { escape(&m.result(replacement).unwrap()) } else { "-".into() };
    let split = regex.split_count_at(input, count.max(0), startat).unwrap();
    let split: Vec<_> = split.into_iter().map(escape).collect();
    [escape(&replaced), result, split.join("\u{a6}")].join("\t")
}

fn find(options: u32, pattern: &str, input: &str) -> String {
    let regex = match Regex::with_options(pattern, RegexOptions::from_bits(options)) {
        Ok(regex) => regex,
        Err(error) => return describe_error(&error, pattern),
    };
    let matches = regex.matches(input).unwrap();
    let all: Vec<_> = matches.iter().take(30).map(|m| describe(m)).collect();

    // The other ways to go over the matches agree.
    assert_eq!(regex.count(input).unwrap(), matches.count());
    assert_eq!(regex.is_match(input).unwrap(), matches.count() > 0);
    let found: Vec<_> = regex.enumerate_matches(input).map(|m| m.map(|m| (m.index(), m.length())).unwrap()).collect();
    assert_eq!(found, matches.iter().map(|m| (m.index(), m.length())).collect::<Vec<_>>());
    let mut next = regex.match_(input).unwrap();
    for m in matches.iter().take(30) {
        assert_eq!(describe(&next), describe(m));
        next = next.next_match().unwrap();
    }

    let chars = input.chars().count();
    let middle = regex.match_at(input, offset(input, chars / 2)).unwrap();
    let (from, to) = (offset(input, chars / 3), offset(input, chars - chars.div_ceil(4)));
    let part = regex.match_range(input, from, to - from).unwrap();
    let replaced = regex.replace_count(input, "[$&$1$+]", 3).unwrap();
    let split = regex.split_count(input, 4).unwrap();
    let split: Vec<_> = split.into_iter().map(escape).collect();
    [
        escape(&regex.get_group_names().join(",")),
        all.join("/"),
        describe(&middle),
        describe(&part),
        escape(&replaced),
        split.join("\u{a6}"),
    ]
    .join("\t")
}

#[test]
fn matches_dotnet() {
    // Set the variable to compare with another file.
    let cases = match std::env::var("DOTNET_REGEX_CASES") {
        Ok(path) => std::fs::read_to_string(path).unwrap(),
        Err(_) => include_str!("dotnet_cases.txt").to_owned(),
    };
    let mut failures = Vec::new();
    for line in cases.lines() {
        let given = match &line[..1] {
            "S" | "U" => 2,
            "R" => 7,
            _ => 3,
        };
        let (split, _) = line.match_indices('\t').nth(given - 1).unwrap();
        let expected = &line[split + 1..];
        let fields: Vec<_> = line[..split].split('\t').map(unescape).collect();
        let result = std::panic::catch_unwind(|| match &*fields[0] {
            "S" => escape(&Regex::escape(&fields[1])),
            "U" => Regex::unescape(&fields[1]).map_or_else(|error| describe_error(&error, &fields[1]), |s| escape(&s)),
            "R" => replace(&fields),
            options => find(options.parse().unwrap(), &fields[1], &fields[2]),
        })
        .unwrap_or_else(|_| "panicked".into());
        if result != expected {
            failures.push(format!("{}\n  .NET: {expected}\n  here: {result}", &line[..split]));
        }
    }
    assert!(failures.is_empty(), "{} differ:\n{}", failures.len(), failures.join("\n"));
}
