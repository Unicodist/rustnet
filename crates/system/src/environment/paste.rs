//! `PasteArguments` from .NET: joins arguments into one command line that
//! `CommandLineToArgvW` (and the CLR's own parser) splits back apart.

const QUOTE: char = '"';
const BACKSLASH: char = '\\';

/// `PasteArguments.Paste`. With `argv0_rules` (Windows), the first argument
/// is quoted with the simpler `argv[0]` rules: wrapped in quotes when empty or
/// containing white space, never escaped. An `argv[0]` containing a quote
/// (impossible for a real Windows path, and an `ApplicationException` in
/// .NET) falls back to the regular escaping.
pub(crate) fn paste(arguments: &[String], argv0_rules: bool) -> String {
    let mut out = String::with_capacity(arguments.iter().map(|a| a.len() + 3).sum());
    for (i, argument) in arguments.iter().enumerate() {
        if i == 0 && argv0_rules && !argument.contains(QUOTE) {
            if argument.is_empty() || argument.chars().any(char::is_whitespace) {
                out.push(QUOTE);
                out.push_str(argument);
                out.push(QUOTE);
            } else {
                out.push_str(argument);
            }
        } else {
            append_argument(&mut out, argument);
        }
    }
    out
}

/// `PasteArguments.AppendArgument`.
pub(crate) fn append_argument(out: &mut String, argument: &str) {
    if !out.is_empty() {
        out.push(' ');
    }
    if !argument.is_empty() && !argument.chars().any(|c| c.is_whitespace() || c == QUOTE) {
        out.push_str(argument);
        return;
    }
    out.push(QUOTE);
    let mut chars = argument.chars().peekable();
    while let Some(c) = chars.next() {
        if c == BACKSLASH {
            let mut slashes = 1;
            while chars.next_if_eq(&BACKSLASH).is_some() {
                slashes += 1;
            }
            match chars.peek() {
                // Backslashes before the closing quote are doubled.
                None => push_n(out, BACKSLASH, slashes * 2),
                // Backslashes before a literal quote are doubled, plus one to escape it.
                Some(&QUOTE) => {
                    push_n(out, BACKSLASH, slashes * 2 + 1);
                    out.push(QUOTE);
                    chars.next();
                }
                Some(_) => push_n(out, BACKSLASH, slashes),
            }
        } else if c == QUOTE {
            out.push(BACKSLASH);
            out.push(QUOTE);
        } else {
            out.push(c);
        }
    }
    out.push(QUOTE);
}

fn push_n(out: &mut String, c: char, n: usize) {
    out.extend(std::iter::repeat_n(c, n));
}
