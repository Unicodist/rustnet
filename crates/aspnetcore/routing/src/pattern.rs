//! `RoutePattern`: parsing route templates such as `/orders/{id:int}`.

use rustnet_system::{Exception, ExceptionKind, Result};
use std::fmt;
use std::sync::Arc;

/// `RoutePattern`: a parsed route template.
///
/// ```
/// use rustnet_aspnetcore_routing::RoutePattern;
///
/// let pattern = RoutePattern::parse("/files/{name}.{ext?}")?;
/// assert_eq!(pattern.raw_text(), "/files/{name}.{ext?}");
/// assert!(RoutePattern::parse("/orders/{id").is_err());
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone)]
pub struct RoutePattern {
    raw_text: String,
    pub(crate) segments: Vec<Segment>,
}

/// The parts between two slashes: usually one literal or parameter.
#[derive(Debug, Clone)]
pub(crate) struct Segment {
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone)]
pub(crate) enum Part {
    Literal(String),
    Parameter(Parameter),
}

/// `RoutePatternParameterPart`
#[derive(Debug, Clone, Default)]
pub(crate) struct Parameter {
    pub name: Arc<str>,
    pub default: Option<String>,
    pub optional: bool,
    pub catch_all: bool,
    pub constraints: Vec<ConstraintReference>,
}

/// `name` or `name(argument)` after a colon.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ConstraintReference {
    pub name: String,
    pub argument: Option<String>,
}

impl Segment {
    /// The segment's only part, if it has just one.
    pub fn simple(&self) -> Option<&Part> {
        match self.parts.as_slice() {
            [part] => Some(part),
            _ => None,
        }
    }

    /// Whether a path may leave the segment out (at its end).
    pub fn can_be_missing(&self) -> bool {
        matches!(self.simple(), Some(Part::Parameter(p)) if p.optional || p.catch_all || p.default.is_some())
    }

    /// `RoutePrecedence.ComputeInboundPrecedenceDigit`: lower is more specific.
    pub fn precedence(&self) -> u8 {
        match self.simple() {
            None => 2,
            Some(Part::Literal(_)) => 1,
            Some(Part::Parameter(p)) => (if p.catch_all { 5 } else { 3 }) - u8::from(!p.constraints.is_empty()),
        }
    }
}

impl fmt::Display for Segment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for part in &self.parts {
            match part {
                Part::Literal(text) => f.write_str(text)?,
                Part::Parameter(p) => write!(f, "{{{}{}}}", p.name, if p.optional { "?" } else { "" })?,
            }
        }
        Ok(())
    }
}

const INCOMPLETE: &str = "There is an incomplete parameter in the route template. Check that each '{' character has a \
     matching '}' character.";
const UNESCAPED: &str = "In a route parameter, '{' and '}' must be escaped with '{{' and '}}'.";

impl RoutePattern {
    /// `RoutePatternFactory.Parse(pattern)`. Fails with
    /// `RoutePatternException` when the template is malformed.
    pub fn parse(pattern: &str) -> Result<Self> {
        let error = |message: &str| Err(pattern_exception(pattern, message));
        let trimmed = if let Some(rest) = pattern.strip_prefix("~/") {
            rest
        } else if pattern.starts_with('~') {
            return error("The route template cannot start with a '~' character unless followed by a '/'.");
        } else {
            pattern.strip_prefix('/').unwrap_or(pattern)
        };
        let mut segments = Vec::new();
        let mut rest = trimmed.strip_suffix('/').filter(|t| !t.is_empty()).unwrap_or(trimmed);
        while !rest.is_empty() {
            let (segment, after) = parse_segment(rest).map_err(|message| pattern_exception(pattern, &message))?;
            if segment.parts.is_empty() {
                return error(
                    "The route template separator character '/' cannot appear consecutively. It must be separated by \
                     either a parameter or a literal value.",
                );
            }
            segments.push(segment);
            rest = after;
        }
        validate(&segments).map_err(|message| pattern_exception(pattern, &message))?;
        Ok(Self { raw_text: pattern.to_owned(), segments })
    }

    /// `RawText`: the template as written.
    pub fn raw_text(&self) -> &str {
        &self.raw_text
    }

    /// The names of the parameters, in order.
    pub fn parameter_names(&self) -> impl Iterator<Item = &str> + '_ {
        self.parameters().map(|p| &*p.name)
    }

    pub(crate) fn parameters(&self) -> impl Iterator<Item = &Parameter> + '_ {
        self.segments.iter().flat_map(|segment| &segment.parts).filter_map(|part| match part {
            Part::Parameter(parameter) => Some(parameter),
            Part::Literal(_) => None,
        })
    }
}

impl fmt::Display for RoutePattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw_text)
    }
}

fn pattern_exception(pattern: &str, message: &str) -> Exception {
    Exception::of_kind(
        ExceptionKind::Custom("Microsoft.AspNetCore.Routing.Patterns.RoutePatternException".into()),
        format!("{message} (route template \"{pattern}\")"),
    )
}

type Parsed<T> = std::result::Result<T, String>;

/// Parses up to the next `/`; returns what follows it.
fn parse_segment(text: &str) -> Parsed<(Segment, &str)> {
    let mut parts = Vec::new();
    let mut literal = String::new();
    let mut chars = text.char_indices().peekable();
    let mut rest = "";
    while let Some((i, c)) = chars.next() {
        match c {
            '/' => {
                rest = &text[i + 1..];
                if rest.is_empty() {
                    // Only reached for "a//": a trailing slash was removed before.
                    return Err("The route template separator character '/' cannot appear consecutively. It must be \
                         separated by either a parameter or a literal value."
                        .into());
                }
                break;
            }
            '{' | '}' if chars.next_if(|(_, next)| *next == c).is_some() => literal.push(c),
            '}' => return Err(INCOMPLETE.into()),
            '{' => {
                if !literal.is_empty() {
                    parts.push(Part::Literal(std::mem::take(&mut literal)));
                }
                let mut content = String::new();
                loop {
                    match chars.next() {
                        None => return Err(INCOMPLETE.into()),
                        Some((_, brace @ ('{' | '}'))) => {
                            if chars.next_if(|(_, next)| *next == brace).is_some() {
                                content.push(brace);
                            } else if brace == '}' {
                                break;
                            } else {
                                return Err(UNESCAPED.into());
                            }
                        }
                        Some((_, c)) => content.push(c),
                    }
                }
                parts.push(Part::Parameter(parse_parameter(&content)?));
            }
            '?' => {
                return Err(format!(
                    "The literal section '{literal}?' is invalid. Literal sections cannot contain the '?' character."
                ));
            }
            c => literal.push(c),
        }
    }
    if !literal.is_empty() {
        parts.push(Part::Literal(literal));
    }
    Ok((Segment { parts }, rest))
}

/// Parses what is between the braces: `*name:constraint(arg)=default?`.
fn parse_parameter(content: &str) -> Parsed<Parameter> {
    let mut parameter = Parameter::default();
    let mut text = content;
    // `*` and `**` match alike; they differ when generating links.
    if let Some(rest) = text.strip_prefix("**").or_else(|| text.strip_prefix('*')) {
        parameter.catch_all = true;
        text = rest;
    }
    if let Some(rest) = text.strip_suffix('?') {
        parameter.optional = true;
        text = rest;
    }
    let name_end = text.find([':', '=']).unwrap_or(text.len());
    let name = &text[..name_end];
    if name.is_empty() || name.contains(['{', '}', '/', '?', '*']) {
        return Err(format!(
            "The route parameter name '{name}' is invalid. Route parameter names must be non-empty and cannot contain \
             these characters: '{{', '}}', '/'. The '?' character marks a parameter as optional, and can occur only at \
             the end of the parameter. The '*' character marks a parameter as catch-all, and can occur only at the \
             start of the parameter."
        ));
    }
    parameter.name = name.into();
    text = &text[name_end..];
    while let Some(rest) = text.strip_prefix(':') {
        let end = rest.find([':', '=', '(']).unwrap_or(rest.len());
        let name = rest[..end].to_owned();
        text = &rest[end..];
        let mut argument = None;
        if let Some(inner) = text.strip_prefix('(') {
            // An argument may contain parentheses and colons: it ends at the
            // `)` that something after a constraint, or nothing, follows.
            let close = inner
                .match_indices(')')
                .map(|(i, _)| i)
                .find(|i| matches!(inner.as_bytes().get(i + 1), None | Some(b':' | b'=')))
                .ok_or_else(|| format!("The constraint '{name}' is missing its closing parenthesis."))?;
            argument = Some(inner[..close].to_owned());
            text = &inner[close + 1..];
        }
        if !name.is_empty() {
            parameter.constraints.push(ConstraintReference { name, argument });
        }
    }
    if let Some(default) = text.strip_prefix('=') {
        parameter.default = Some(default.to_owned());
    }
    match &parameter {
        Parameter { catch_all: true, optional: true, .. } => {
            Err("A catch-all parameter cannot be marked optional.".into())
        }
        Parameter { optional: true, default: Some(_), .. } => {
            Err("An optional parameter cannot have default value.".into())
        }
        _ => Ok(parameter),
    }
}

fn validate(segments: &[Segment]) -> Parsed<()> {
    let mut names: Vec<&str> = Vec::new();
    for (i, segment) in segments.iter().enumerate() {
        for (j, part) in segment.parts.iter().enumerate() {
            let Part::Parameter(parameter) = part else { continue };
            if names.iter().any(|name| name.eq_ignore_ascii_case(&parameter.name)) {
                return Err(format!(
                    "The route parameter name '{}' appears more than one time in the route template.",
                    parameter.name
                ));
            }
            names.push(&parameter.name);
            if parameter.catch_all && segment.parts.len() > 1 {
                return Err("A path segment that contains more than one section, such as a literal section or a \
                     parameter, cannot contain a catch-all parameter."
                    .into());
            }
            if parameter.catch_all && i + 1 < segments.len() {
                return Err("A catch-all parameter can only appear as the last segment of the route template.".into());
            }
            if matches!(segment.parts.get(j + 1), Some(Part::Parameter(_))) {
                return Err(
                    "A path segment cannot contain two consecutive parameters. They must be separated by a '/' \
                     or by a literal string."
                        .into(),
                );
            }
            if parameter.optional && segment.parts.len() > 1 {
                if j + 1 < segment.parts.len() {
                    return Err(format!(
                        "An optional parameter must be at the end of the segment. In the segment '{segment}', optional \
                         parameter '{}' is followed by other text.",
                        parameter.name
                    ));
                }
                if !matches!(&segment.parts[j - 1], Part::Literal(text) if text.ends_with('.')) {
                    return Err(format!(
                        "In the segment '{segment}', the optional parameter '{}' is preceded by an invalid segment. \
                         Only a period (.) can precede an optional parameter.",
                        parameter.name
                    ));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parameters(pattern: &str) -> Vec<Parameter> {
        RoutePattern::parse(pattern).unwrap().parameters().cloned().collect()
    }

    #[test]
    fn parses_parameters() {
        let p = &parameters("/a/{id:int:range(1,10)}")[0];
        assert_eq!(&*p.name, "id");
        assert_eq!(p.constraints[0], ConstraintReference { name: "int".into(), argument: None });
        assert_eq!(p.constraints[1], ConstraintReference { name: "range".into(), argument: Some("1,10".into()) });
        let p = &parameters(r"{ssn:regex(^\d{{3}}-(a|b)x:y$):alpha=5}")[0];
        assert_eq!(p.constraints[0].argument.as_deref(), Some(r"^\d{3}-(a|b)x:y$"));
        assert_eq!((p.constraints[1].name.as_str(), p.default.as_deref()), ("alpha", Some("5")));
        assert!(parameters("{**rest}")[0].catch_all);
        assert!(parameters("a/{b?}")[0].optional);
        assert_eq!(RoutePattern::parse("/a{{b}}c/").unwrap().segments[0].to_string(), "a{b}c");
        assert!(RoutePattern::parse("/").unwrap().segments.is_empty());
    }

    #[test]
    fn rejects_malformed_templates() {
        for bad in [
            "{a",
            "a}",
            "{a{b}",
            "{}",
            "{a}/{A}",
            "a//b",
            "a//",
            "//",
            "{*a}/b",
            "x{*a}",
            "{*a?}",
            "{a}{b}",
            "{a?}x",
            "{a}-{b?}",
            "a?b",
            "~a",
            "{a=1?}",
            "{a:range(1}",
            "{a/b}",
        ] {
            assert!(RoutePattern::parse(bad).is_err(), "{bad}");
        }
    }
}
