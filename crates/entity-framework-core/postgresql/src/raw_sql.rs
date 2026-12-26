//! `SqlQueryParser`: takes SQL of the application apart, because the protocol
//! has one statement per message.

use std::ops::Range;

use rustnet_entity_framework_core_relational::storage::DbCommand;
use rustnet_system::{Exception, Result};

/// What there is in a text, without white space and comments.
enum Token {
    /// A word that isn't quoted.
    Word,
    /// `$1`
    Parameter,
    Symbol(char),
    /// A text or a quoted name.
    Quoted,
}

struct Tokens<'a> {
    sql: &'a str,
    position: usize,
}

impl Tokens<'_> {
    /// Goes on after `end`, or to the end of the SQL if it isn't there.
    fn skip_to(&mut self, start: usize, end: &str) {
        self.position = self.sql[start..].find(end).map_or(self.sql.len(), |i| start + i + end.len());
    }

    /// A text with `\'`.
    fn skip_escaped(&mut self, start: usize) {
        let mut characters = self.sql[start..].char_indices();
        while let Some((index, c)) = characters.next() {
            match c {
                '\\' => drop(characters.next()),
                '\'' => {
                    self.position = start + index + 1;
                    return;
                }
                _ => {}
            }
        }
        self.position = self.sql.len();
    }

    /// `/* a /* b */ c */`
    fn skip_block_comment(&mut self) {
        let mut depth = 0;
        while let Some(rest) = self.sql.get(self.position..).filter(|r| !r.is_empty()) {
            if rest.starts_with("/*") {
                depth += 1;
                self.position += 2;
            } else if rest.starts_with("*/") {
                depth -= 1;
                self.position += 2;
                if depth == 0 {
                    return;
                }
            } else {
                self.position += rest.chars().next().map_or(1, char::len_utf8);
            }
        }
    }
}

impl Iterator for Tokens<'_> {
    type Item = (Token, Range<usize>);

    fn next(&mut self) -> Option<Self::Item> {
        let is_word = |c: char| c.is_alphanumeric() || c == '_' || !c.is_ascii();
        loop {
            let start = self.position;
            let rest = &self.sql[start..];
            let first = rest.chars().next()?;
            let after = start + first.len_utf8();
            let token = match first {
                c if c.is_whitespace() => {
                    self.position = after;
                    continue;
                }
                '-' if rest.starts_with("--") => {
                    self.position = start + rest.find(['\n', '\r']).unwrap_or(rest.len());
                    continue;
                }
                '/' if rest.starts_with("/*") => {
                    self.skip_block_comment();
                    continue;
                }
                // `''` in it is the start of another one.
                '\'' | '"' => {
                    self.skip_to(after, if first == '"' { "\"" } else { "'" });
                    Token::Quoted
                }
                'e' | 'E' if rest[1..].starts_with('\'') => {
                    self.skip_escaped(start + 2);
                    // `'a''b'` goes on as such a text.
                    while self.sql[self.position..].starts_with('\'') {
                        self.skip_escaped(self.position + 1);
                    }
                    Token::Quoted
                }
                '$' => {
                    let digits = rest[1..].find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len() - 1);
                    let tag = rest[1..].find(|c| !is_word(c)).unwrap_or(rest.len() - 1);
                    if digits > 0 {
                        self.position = after + digits;
                        Token::Parameter
                    } else if rest[1 + tag..].starts_with('$') {
                        // `$tag$ text $tag$`
                        self.skip_to(after + tag + 1, &rest[..tag + 2]);
                        Token::Quoted
                    } else {
                        self.position = after;
                        Token::Symbol('$')
                    }
                }
                c if is_word(c) => {
                    self.position = start + rest.find(|c| !is_word(c) && c != '$').unwrap_or(rest.len());
                    Token::Word
                }
                c => {
                    self.position = after;
                    Token::Symbol(c)
                }
            };
            return Some((token, start..self.position));
        }
    }
}

/// Counts what `;` can be in without being the end of a statement.
#[derive(Default)]
struct Nesting<'a> {
    parentheses: usize,
    /// `BEGIN ATOMIC ... END`, the body of a function, and `CASE` in it.
    blocks: usize,
    last_word: &'a str,
}

impl<'a> Nesting<'a> {
    fn add(&mut self, token: &Token, text: &'a str) {
        let is = |word: &str| text.eq_ignore_ascii_case(word);
        match token {
            Token::Symbol('(') => self.parentheses += 1,
            Token::Symbol(')') => self.parentheses = self.parentheses.saturating_sub(1),
            Token::Word if is("ATOMIC") && self.last_word.eq_ignore_ascii_case("BEGIN") => self.blocks += 1,
            Token::Word if is("CASE") && self.blocks > 0 => self.blocks += 1,
            Token::Word if is("END") => self.blocks = self.blocks.saturating_sub(1),
            _ => {}
        }
        self.last_word = if matches!(token, Token::Word) { text } else { "" };
    }
}

/// The statements of a command, or `None` if it is just one. Each has the
/// parameters that it uses. An error if none of them uses one, which the server
/// couldn't know: then it is a mistake such as `LIKE '%{0}%'`.
pub(crate) fn split(command: &DbCommand) -> Result<Option<Vec<DbCommand>>> {
    let sql = &*command.text;
    // `;` at the end is allowed.
    if !sql.trim_end_matches(|c: char| c == ';' || c.is_whitespace()).contains(';') {
        return Ok(None);
    }
    let mut unused = vec![true; command.parameters.len()];
    let mut commands = Vec::new();
    let mut statement = Statement::new(command);
    let mut nesting = Nesting::default();
    for (token, range) in (Tokens { sql, position: 0 }) {
        if matches!(token, Token::Symbol(';')) && nesting.parentheses == 0 && nesting.blocks == 0 {
            statement.parameters.iter().for_each(|p| unused[*p] = false);
            commands.extend(statement.finish(range.start));
            statement = Statement::new(command);
            statement.copied = range.end;
            nesting = Nesting::default();
            continue;
        }
        statement.is_empty = false;
        nesting.add(&token, &sql[range.clone()]);
        if let Token::Parameter = token {
            statement.add_parameter(range);
        }
    }
    statement.parameters.iter().for_each(|p| unused[*p] = false);
    commands.extend(statement.finish(sql.len()));
    if commands.len() < 2 {
        return Ok(None);
    }
    match unused.iter().position(|unused| *unused) {
        None => Ok(Some(commands)),
        Some(index) => Err(Exception::invalid_operation(format!(
            "The SQL doesn't use the parameter '${}'. In quotes, its placeholder is a part of the text: remove them, \
             because the value needs none.",
            index + 1
        ))),
    }
}

struct Statement<'a> {
    command: &'a DbCommand,
    text: String,
    /// Until where the SQL is in `text`.
    copied: usize,
    /// The parameters it uses, in the order of their new numbers.
    parameters: Vec<usize>,
    is_empty: bool,
}

impl<'a> Statement<'a> {
    fn new(command: &'a DbCommand) -> Self {
        Self { command, text: String::new(), copied: 0, parameters: Vec::new(), is_empty: true }
    }

    fn add_parameter(&mut self, range: Range<usize>) {
        let sql = &*self.command.text;
        let index = sql[range.start + 1..range.end].parse::<usize>().ok().and_then(|n| n.checked_sub(1));
        // The server complains about others.
        let Some(index) = index.filter(|i| *i < self.command.parameters.len()) else { return };
        let position = self.parameters.iter().position(|p| *p == index).unwrap_or_else(|| {
            self.parameters.push(index);
            self.parameters.len() - 1
        });
        self.text.push_str(&sql[self.copied..range.start]);
        self.text.push_str(&format!("${}", position + 1));
        self.copied = range.end;
    }

    fn finish(mut self, end: usize) -> Option<DbCommand> {
        if self.is_empty {
            return None;
        }
        self.text.push_str(&self.command.text[self.copied..end]);
        let parameters = self.parameters.iter().map(|p| self.command.parameters[*p].clone()).collect();
        Some(DbCommand { text: self.text.trim().into(), parameters, ..self.command.clone() })
    }
}

#[cfg(test)]
mod tests {
    use rustnet_entity_framework_core::DbValue;

    use super::*;

    fn texts(sql: &str) -> Vec<String> {
        // As many as it uses.
        let count = (1..4).rev().find(|n| sql.contains(&format!("${n}"))).unwrap_or_default();
        let parameters = (1..=count).map(DbValue::Int32).collect();
        let commands = split(&DbCommand { parameters, ..DbCommand::new(sql) }).unwrap().unwrap_or_default();
        let describe = |c: &DbCommand| {
            let numbers = c.parameters.iter().map(|p| p.as_integer().unwrap().to_string());
            format!("{} [{}]", c.text, numbers.collect::<Vec<_>>().join(""))
        };
        commands.iter().map(describe).collect()
    }

    #[test]
    fn finds_the_statements() {
        assert_eq!(texts("SELECT 1; SELECT 2"), ["SELECT 1 []", "SELECT 2 []"]);
        assert_eq!(texts("a $2, $1, $2;; -- x;\n b $3 $1; /* ; */ "), ["a $1, $2, $1 [21]", "-- x;\n b $1 $2 [31]"]);
        assert_eq!(texts("é $1 'é;$9'; ü$1 $9"), ["é $1 'é;$9' [1]", "ü$1 $9 []"]);
        let parameters = vec![DbValue::Int32(1), DbValue::Int32(2)];
        let error = split(&DbCommand { parameters, ..DbCommand::new("SELECT $1; SELECT '$2'") }).unwrap_err();
        assert!(error.message().contains("doesn't use the parameter '$2'"), "{error}");
        for one in [
            "SELECT 1",
            "SELECT 1 ; ",
            "SELECT ';'",
            "SELECT 'it''s;'",
            r"SELECT E'\';' ''';'",
            r"SELECT e'\\\';'';'",
            "SELECT \";\" ;",
            "SELECT $$ ; $$",
            "SELECT $a$ ; $$ ; $b$ ; $a$",
            "SELECT 1 /* ; /* ; */ ; */ + 1",
            "SELECT 1 -- ;",
            "CREATE RULE r AS ON INSERT TO t DO ALSO (SELECT 1; SELECT 2)",
            "CREATE FUNCTION f() BEGIN ATOMIC SELECT CASE WHEN true THEN 1 END; SELECT 2; END;",
            "SELECT 'not closed ;",
            "/* not closed ;",
            "SELECT $a$ ;",
        ] {
            assert!(texts(one).is_empty(), "{one}: {:?}", texts(one));
        }
        for two in [
            r"SELECT '\'; SELECT 1",
            r"SELECT E'\\'; SELECT 1",
            "SELECT a$b$c; SELECT a$b$c",
            "BEGIN; END",
            "CREATE FUNCTION f() BEGIN ATOMIC SELECT 1; END; SELECT f()",
            "SELECT name'a'; SELECT 1",
        ] {
            assert_eq!(texts(two).len(), 2, "{two}");
        }
    }
}
