//! The parts of the API, and the limits. What patterns match is compared
//! with .NET in `src/tests.rs`.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use rustnet_system::{Exception, ExceptionKind, Result, TimeSpan};
use rustnet_text_regular_expressions::{Regex, RegexExceptionExt, RegexOptions, RegexParseError};

fn param(error: &Exception) -> &str {
    assert!(error.is(&ExceptionKind::ArgumentOutOfRangeException), "{error}");
    error.param_name().unwrap()
}

#[test]
fn groups_by_number_and_name() -> Result<()> {
    let regex = Regex::new(r"(?<year>\d{4})-(\d\d)(?:-(?<day>\d\d))?")?;
    assert_eq!(regex.get_group_names(), ["0", "1", "year", "day"]);
    assert_eq!(regex.get_group_numbers(), [0, 1, 2, 3]);
    assert_eq!(regex.group_name_from_number(2), "year");
    assert_eq!(regex.group_name_from_number(9), "");
    assert_eq!(regex.group_number_from_name("day"), 3);
    assert_eq!(regex.group_number_from_name("1"), 1);
    assert_eq!(regex.group_number_from_name("month"), -1);

    let m = regex.match_("on 2025-12, late")?;
    assert!(m.success());
    assert_eq!((m.index(), m.length(), m.value()), (3, 7, "2025-12"));
    let groups = m.groups();
    assert_eq!(groups.count(), 4);
    assert_eq!(groups["year"].value(), "2025");
    assert_eq!(groups[1].value(), "12");
    // A group that took no part, and one that doesn't exist.
    assert!(!groups["day"].success());
    assert_eq!(groups["day"].value(), "");
    assert!(!groups["month"].success());
    assert!(!groups[17].success());
    assert!(groups.contains_key("day") && !groups.contains_key("month"));
    assert!(groups.try_get_value("month").is_none());
    assert_eq!(groups.keys().collect::<Vec<_>>(), ["0", "1", "year", "day"]);
    Ok(())
}

#[test]
fn every_capture_of_a_group() -> Result<()> {
    let m = Regex::new(r"(?:(\w)-?)+")?.match_("a-b-c")?;
    let captures: Vec<_> = m.groups()[1].captures().iter().map(|c| (c.index(), c.value())).collect();
    assert_eq!(captures, [(0, "a"), (2, "b"), (4, "c")]);
    assert_eq!(m.groups()[1].value(), "c");
    assert_eq!(m.captures().count(), 1);
    Ok(())
}

#[test]
fn balancing_groups() -> Result<()> {
    let regex = Regex::new(r"^(?:[^()]|(?<open>\()|(?<inside-open>\)))*(?(open)(?!))$")?;
    let m = regex.match_("a(b(c)d)")?;
    let inside: Vec<_> = m.groups()["inside"].captures().iter().map(|c| c.value()).collect();
    assert_eq!(inside, ["c", "b(c)d"]);
    assert!(!m.groups()["open"].success());
    assert!(!regex.is_match("a(b(c)d")?);
    Ok(())
}

#[test]
fn a_failed_match() -> Result<()> {
    let m = Regex::new("x")?.match_("abc")?;
    assert!(!m.success());
    assert_eq!((m.index(), m.length(), m.value()), (0, 0, ""));
    assert!(!m.next_match()?.success());
    assert!(!m.groups()[0].success());
    let error = m.result("$0").unwrap_err();
    assert!(error.is(&ExceptionKind::NotSupportedException));
    assert_eq!(error.message(), "Result cannot be called on a failed Match.");
    Ok(())
}

#[test]
fn text_is_utf8() -> Result<()> {
    let text = "héé 😀!";
    let m = Regex::new("é+")?.match_(text)?;
    assert_eq!((m.index(), m.length()), (1, 4));
    // An emoji is one character, also when written as two escapes.
    assert_eq!(Regex::new(r"\s.!")?.match_(text)?.value(), " 😀!");
    assert_eq!(Regex::new(r"[\uD83D\uDE00]!")?.match_(text)?.value(), "😀!");
    assert_eq!(Regex::new(r"\uD83D\uDE00+")?.match_("😀😀")?.value(), "😀😀");
    assert!(!Regex::new(r"\uD83D")?.is_match(text)?);
    assert!(!Regex::new(r"[\uD800-\uDFFF]")?.is_match(text)?);
    // Empty matches never land inside a character.
    assert_eq!(Regex::new("")?.replace("é😀", "-")?, "-é-😀-");
    assert_eq!(Regex::with_options("", RegexOptions::RIGHT_TO_LEFT)?.replace("é😀", "-")?, "-é-😀-");
    assert_eq!(Regex::new(r"\w")?.count("𝒜𐐀")?, 2);

    for startat in [2, 100] {
        let regex = Regex::new("é")?;
        assert_eq!(param(&regex.match_at(text, startat).unwrap_err()), "startat");
        assert_eq!(param(&regex.is_match_at(text, startat).unwrap_err()), "startat");
        assert_eq!(param(&regex.matches_at(text, startat).unwrap_err()), "startat");
        assert_eq!(param(&regex.enumerate_matches_at(text, startat).unwrap_err()), "startat");
        assert_eq!(param(&regex.count_at(text, startat).unwrap_err()), "startat");
        assert_eq!(param(&regex.replace_count_at(text, "", 1, startat).unwrap_err()), "startat");
        assert_eq!(param(&regex.split_count_at(text, 2, startat).unwrap_err()), "startat");
        assert_eq!(param(&regex.match_range(text, 1, startat - 1).unwrap_err()), "length");
        assert_eq!(param(&regex.match_range(text, startat, 0).unwrap_err()), "startat");
    }
    assert_eq!(param(&Regex::new("a")?.match_range("a", 1, usize::MAX).unwrap_err()), "length");
    Ok(())
}

#[test]
fn a_part_of_the_text() -> Result<()> {
    let regex = Regex::new(r"^\w+$")?;
    let m = regex.match_range("one two three", 4, 3)?;
    assert_eq!((m.index(), m.value()), (4, "two"));
    assert!(!m.next_match()?.success());
    // `match_at` still sees what comes before.
    assert!(!regex.match_at("one two", 4)?.success());
    assert_eq!(Regex::new(r"(?<=(.))\w+")?.match_at("one two", 4)?.groups()[1].value(), " ");
    let mut m = Regex::new("(a)")?.match_range("aaaa", 1, 2)?;
    let mut found = Vec::new();
    while m.success() {
        found.push((m.index(), m.groups()[1].index()));
        m = m.next_match()?;
    }
    assert_eq!(found, [(1, 1), (2, 2)]);
    assert_eq!(Regex::new("a")?.match_range("xaaax", 1, 3)?.result("[$`|$'|$_]")?, "[|aa|xaaax]");
    Ok(())
}

#[test]
fn replacing() -> Result<()> {
    let regex = Regex::new(r"(?<first>\w)(\w)")?;
    assert_eq!(regex.replace("ab cd", "$1${first}$$$2")?, "ba$a dc$c");
    assert!(matches!(regex.replace("- -", "x")?, Cow::Borrowed("- -")));
    assert!(matches!(regex.replace_count("ab", "x", 0)?, Cow::Borrowed("ab")));
    assert_eq!(regex.replace_count("ab cd ef", "x", 2)?, "x x ef");
    assert_eq!(regex.replace_count_at("ab cd ef", "x", 1, 3)?, "ab x ef");
    assert_eq!(param(&regex.replace_count("ab", "x", -2).unwrap_err()), "count");

    let mut calls = 0;
    let numbered = regex.replace_with_count(
        "ab cd ef",
        |m| {
            calls += 1;
            format!("{}{calls}", m.groups()["first"].value())
        },
        2,
    )?;
    assert_eq!(numbered, "a1 c2 ef");
    assert_eq!(regex.replace_with_count_at("ab cd", |_| "", -1, 3)?, "ab ");

    let backwards = Regex::with_options(r"\d", RegexOptions::RIGHT_TO_LEFT)?;
    assert_eq!(backwards.replace_count("1 2 3", "x", 2)?, "1 x x");
    Ok(())
}

/// An evaluator may use the expression that calls it.
#[test]
fn evaluators_can_match_again() -> Result<()> {
    let regex = Regex::new("[a-z]+")?;
    let result = regex.replace_with("ab 1 cd", |m| {
        let inner = regex.replace_with(m.value(), |m| m.value().to_uppercase()).unwrap();
        format!("<{inner}>")
    })?;
    assert_eq!(result, "<AB> 1 <CD>");
    Ok(())
}

#[test]
fn splitting() -> Result<()> {
    let regex = Regex::new(r",\s*")?;
    assert_eq!(regex.split("a, b,c")?, ["a", "b", "c"]);
    assert_eq!(regex.split_count("a, b,c", 2)?, ["a", "b,c"]);
    assert_eq!(regex.split_count("a, b,c", 1)?, ["a, b,c"]);
    assert_eq!(regex.split_count_at("a, b,c", 0, 2)?, ["a, b", "c"]);
    assert_eq!(regex.split("abc")?, ["abc"]);
    assert_eq!(param(&regex.split_count("a", -1).unwrap_err()), "count");
    // Also where the pattern skips group numbers.
    assert_eq!(Regex::new("(?<7>-)")?.split("a-b")?, ["a", "-", "b"]);

    let pieces = |regex: &Regex, text: &str, count| -> Result<Vec<String>> {
        regex.enumerate_splits_count(text, count).map(|range| Ok(text[range?].to_owned())).collect()
    };
    assert_eq!(pieces(&regex, "a, b,c", 0)?, ["a", "b", "c"]);
    assert_eq!(pieces(&regex, "a, b,c", 2)?, ["a", "b,c"]);
    assert_eq!(pieces(&regex, "a, b,c", 1)?, ["a, b,c"]);
    assert_eq!(pieces(&regex, "", 0)?, [""]);
    let backwards = Regex::with_options(",", RegexOptions::RIGHT_TO_LEFT)?;
    assert_eq!(pieces(&backwards, "a,b,c", 0)?, ["c", "b", "a"]);
    assert_eq!(backwards.split_count("a,b,c", 2)?, ["a,b", "c"]);
    Ok(())
}

#[test]
fn static_methods() -> Result<()> {
    assert!(Regex::is_match_pattern("abc", "b")?);
    assert!(Regex::is_match_pattern_options("ABC", "b", RegexOptions::IGNORE_CASE)?);
    assert_eq!(Regex::match_pattern("abc", "[bc]")?.value(), "b");
    assert_eq!(Regex::match_pattern_options("abc", "[bc]", RegexOptions::RIGHT_TO_LEFT)?.value(), "c");
    assert_eq!(Regex::matches_pattern("abc", ".")?.count(), 3);
    assert_eq!(Regex::matches_pattern_options("a\nc", ".", RegexOptions::SINGLELINE)?.count(), 3);
    assert_eq!(Regex::count_pattern("abc", ".")?, 3);
    assert_eq!(Regex::count_pattern_options("a\nc", ".", RegexOptions::SINGLELINE)?, 3);
    assert_eq!(Regex::replace_pattern("abc", "b", "-")?, "a-c");
    assert_eq!(Regex::replace_pattern_options("aBc", "b", "-", RegexOptions::IGNORE_CASE)?, "a-c");
    assert_eq!(Regex::replace_pattern_with("abc", "b", |m| m.value().to_uppercase())?, "aBc");
    let upper = |m: &rustnet_text_regular_expressions::Match<'_>| m.value().to_uppercase();
    assert_eq!(Regex::replace_pattern_with_options("abc", "B", upper, RegexOptions::IGNORE_CASE)?, "aBc");
    assert_eq!(Regex::split_pattern("a1b", r"\d")?, ["a", "b"]);
    assert_eq!(Regex::split_pattern_options("aXb", "x", RegexOptions::IGNORE_CASE)?, ["a", "b"]);
    assert!(Regex::is_match_pattern("", "(").is_err());
    Ok(())
}

#[test]
fn constructor_arguments() -> Result<()> {
    let with = |options| Regex::with_options("a", options).unwrap_err();
    assert_eq!(param(&with(RegexOptions::ECMA_SCRIPT | RegexOptions::RIGHT_TO_LEFT)), "options");
    assert_eq!(param(&with(RegexOptions::from_bits(1 << 20))), "options");
    assert!(with(RegexOptions::NON_BACKTRACKING).is(&ExceptionKind::NotSupportedException));
    for ticks in [0, -1, i64::MAX, TimeSpan::from_milliseconds(f64::from(i32::MAX))?.ticks()] {
        let error = Regex::with_timeout("a", RegexOptions::NONE, TimeSpan::from_ticks(ticks)).unwrap_err();
        assert_eq!(param(&error), "matchTimeout");
    }
    let regex = Regex::with_options("a b", RegexOptions::IGNORE_CASE | RegexOptions::RIGHT_TO_LEFT)?;
    assert!(regex.right_to_left());
    assert_eq!(regex.options(), RegexOptions::IGNORE_CASE | RegexOptions::RIGHT_TO_LEFT);
    assert_eq!(regex.match_timeout(), Regex::INFINITE_MATCH_TIMEOUT);
    assert_eq!(regex.to_string(), "a b");
    assert_eq!("a b".parse::<Regex>()?.to_string(), "a b");
    Ok(())
}

#[test]
fn matching_stops_at_the_timeout() -> Result<()> {
    let timeout = TimeSpan::from_milliseconds(30.0)?;
    let text = "a".repeat(200);
    let slow = Regex::with_timeout("(a|aa)+$b", RegexOptions::MULTILINE, timeout)?;
    let started = Instant::now();
    let errors = [
        slow.is_match(&text).unwrap_err(),
        slow.matches(&text).unwrap_err(),
        slow.replace(&text, "").unwrap_err(),
        slow.split(&text).unwrap_err(),
        slow.enumerate_matches(&text).next().unwrap().unwrap_err(),
    ];
    assert!(started.elapsed() < Duration::from_secs(5));
    for error in errors {
        assert!(error.is(&ExceptionKind::RegexMatchTimeoutException) && error.is(&ExceptionKind::TimeoutException));
        assert_eq!(error.regex_timeout_pattern(), Some("(a|aa)+$b"));
        assert_eq!(error.regex_match_timeout(), Some(timeout));
        assert_eq!(error.regex_parse_error(), None);
    }
    // The enumerators end after the error.
    assert_eq!(slow.enumerate_matches(&text).count(), 1);
    assert_eq!(slow.enumerate_splits(&text).count(), 1);
    // And the expression still works.
    assert!(!slow.is_match("aab")?);
    Ok(())
}

/// None of these goes back much, or at all.
#[test]
fn successful_steps_count_towards_the_timeout() -> Result<()> {
    let timeout = TimeSpan::from_milliseconds(30.0)?;
    let text = "a".repeat(300_000);
    let started = Instant::now();
    let lookahead = Regex::with_timeout("a(?![ab]*c)", RegexOptions::NONE, timeout)?;
    let timed_out = |error: Exception| assert!(error.is(&ExceptionKind::RegexMatchTimeoutException), "{error}");
    timed_out(lookahead.count(&text).unwrap_err());
    timed_out(lookahead.replace(&text, "").unwrap_err());
    timed_out(lookahead.split(&text).unwrap_err());
    for pattern in
        ["(?:a(?=[ab]*))*", "(?:a(?=[ab]*))*?$", r"(?:\b|x){2000000000}", r"(?:a(?<=(a*)))+", r"(?:(?=(a*))a(?=\1|.))+"]
    {
        timed_out(Regex::with_timeout(pattern, RegexOptions::NONE, timeout)?.is_match(&text).unwrap_err());
    }
    for pattern in
        ["(?=[ab]*)".repeat(5000), "(?=[ab]{200000})".repeat(5000), format!("(?i)(?=(a*)){}", r"(?=\1)".repeat(5000))]
    {
        timed_out(Regex::with_timeout(&pattern, RegexOptions::NONE, timeout)?.is_match(&text).unwrap_err());
    }
    // Looking for the start is not quadratic either.
    let signs = "@".repeat(300_000);
    assert_eq!(Regex::new(".{299999,}@")?.match_(&signs)?.length(), 300_000);
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    Ok(())
}

/// A lazy loop in an atomic group doesn't try every place it goes over.
#[test]
fn atomic_groups_that_start_with_a_loop() -> Result<()> {
    for (pattern, text, expected) in [
        ("(?>.+?b)a", "abba", (1, 3)),
        (r"(?>\w+?\d)x", "a11x", (1, 3)),
        ("(?>a+?(?:aa|ab))c", "aaabc", (1, 4)),
        ("(?>[a-c]+?ab)\n", "aabaab\n", (1, 6)),
        ("(?>.+b)a", "abba", (0, 4)),
    ] {
        let m = Regex::new(pattern)?.match_(text)?;
        assert_eq!((m.index(), m.length()), expected, "{pattern}");
    }
    Ok(())
}

/// The popped group can lie after the group that pops it. Then there is
/// nothing between them to capture.
#[test]
fn balancing_with_a_capture_ahead() -> Result<()> {
    let m = Regex::new(r"(?=.*?(?<a>c))(?<b-a>a)")?.match_("abbc")?;
    assert_eq!(m.value(), "a");
    assert!(!m.groups()["a"].success() && !m.groups()["b"].success());
    assert!(!Regex::new(r"(?=.*?(?<a>c))(?<b-a>a)\k<b>")?.is_match("abbbbc")?);
    assert!(!Regex::new(r"(?=.*?(?<a>c))(?<b-a>a)(?<-b>)")?.is_match("abc")?);
    // Going back over it leaves the groups as they were.
    let m = Regex::new(r"(?<b>a)(?=.*?(?<a>c))(?:(?<b-a>a)x|a)")?.match_("aac")?;
    assert_eq!((m.groups()["a"].value(), m.groups()["b"].value()), ("c", "a"));
    Ok(())
}

/// Each of these takes far too long if done the obvious way.
#[test]
fn common_patterns_stay_linear() -> Result<()> {
    let words = "a".repeat(200_000);
    let started = Instant::now();
    assert!(!Regex::new(r"\w+@")?.is_match(&words)?);
    assert!(!Regex::new(r"(\w+)\s")?.is_match(&words)?);
    assert!(!Regex::new(r"[^@]*@")?.is_match(&words)?);
    assert!(!Regex::new(r"\w+\s+$")?.is_match(&words)?);
    assert_eq!(Regex::new(r"\w+\b")?.count(&words)?, 1);
    assert_eq!(Regex::new("a")?.replace(&words, "bb")?.len(), 400_000);
    let captures = Regex::new("(?:(a)|b)*")?.match_(&words)?;
    assert_eq!(captures.groups()[1].captures().count(), 200_000);
    assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
    Ok(())
}

#[test]
fn deep_and_long_patterns() -> Result<()> {
    let deep = || -> Result<()> {
        for (open, close) in [
            ("(", ")"),
            ("(?:", "|b)*"),
            ("(?=a", ")"),
            ("(?(a)a", "|b)"),
            ("(a|b", "c)*d"),
            ("(?>a|b(?=c)", "c)+?d"),
            ("(?<x-x>a|(?!b)", "c){2,3}d"),
        ] {
            let nested = |depth| format!("{}a{}", open.repeat(depth), close.repeat(depth));
            Regex::new(&nested(99))?.is_match("aac")?;
            let error = Regex::new(&nested(100_000)).unwrap_err();
            assert_eq!(error.regex_parse_error(), Some(RegexParseError::Unknown));
        }
        Ok(())
    };
    // The main thread of Windows has 1 MB of stack.
    let thread = std::thread::Builder::new().stack_size(800 << 10).spawn(deep).unwrap();
    thread.join().unwrap()?;
    let started = Instant::now();
    assert!(Regex::new(&"[a-".repeat(100_000)).is_err());
    let words: Vec<String> = (0..20_000).map(|n| format!("word{n}")).collect();
    let any = Regex::new(&words.join("|"))?;
    assert_eq!(any.match_("a word19999")?.value(), "word1");
    assert!(Regex::new(&"a?".repeat(50_000))?.is_match("b")?);
    assert!(Regex::new(&"(a)".repeat(20_000))?.get_group_numbers().len() == 20_001);
    assert!(Regex::new(&"(?<x>a)".repeat(20_000))?.get_group_numbers().len() == 2);
    assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
    Ok(())
}

#[test]
fn threads_share_an_expression() {
    let regex = Regex::new(r"(\d+)-(\w+)").unwrap();
    std::thread::scope(|scope| {
        for thread in 0..4 {
            let regex = &regex;
            scope.spawn(move || {
                for n in 0..500 {
                    let text = format!("x {n}-t{thread}");
                    let m = regex.match_(&text).unwrap();
                    assert_eq!(m.groups()[1].value(), n.to_string());
                    assert_eq!(m.groups()[2].value(), format!("t{thread}"));
                }
            });
        }
    });
}
