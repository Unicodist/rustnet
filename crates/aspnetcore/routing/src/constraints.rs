//! Route constraints and `RouteOptions`.

use crate::pattern::ConstraintReference;
use regex::Regex;
use rustnet_system::{DateTime, Exception, Guid, IParsable, Result};
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

/// `IRouteConstraint`: decides whether a path segment is acceptable for a
/// route parameter.
///
/// Constraints choose between routes; they don't validate input. A value
/// that fails makes the route not match, which usually means a 404.
pub trait IRouteConstraint: Send + Sync {
    /// `Match(...)`: whether `value` satisfies the constraint.
    fn matches(&self, value: &str) -> bool;
}

impl<F: Fn(&str) -> bool + Send + Sync> IRouteConstraint for F {
    fn matches(&self, value: &str) -> bool {
        self(value)
    }
}

type Constraint = Arc<dyn IRouteConstraint>;
type ConstraintFactory = Arc<dyn Fn(Option<&str>) -> Result<Constraint> + Send + Sync>;

/// `RouteOptions`: configure it with `services.configure::<RouteOptions>(...)`.
///
/// ```
/// use rustnet_aspnetcore_routing::RouteOptions;
///
/// let mut options = RouteOptions::default();
/// // options.ConstraintMap.Add("even", typeof(EvenConstraint));
/// options.add_constraint("even", |value: &str| value.parse::<i64>().is_ok_and(|n| n % 2 == 0));
/// ```
#[derive(Clone, Default)]
pub struct RouteOptions {
    constraints: HashMap<String, ConstraintFactory>,
}

impl RouteOptions {
    /// `ConstraintMap.Add(name, type)`: a constraint written `{x:name}`.
    pub fn add_constraint(&mut self, name: &str, constraint: impl IRouteConstraint + 'static) -> &mut Self {
        let constraint: Constraint = Arc::new(constraint);
        self.add_constraint_factory(name, move |_| Ok(constraint.clone()))
    }

    /// Adds a constraint with an argument, written `{x:name(argument)}`:
    /// `factory` receives the text between the parentheses, once per route,
    /// when the application starts.
    pub fn add_constraint_factory<F>(&mut self, name: &str, factory: F) -> &mut Self
    where
        F: Fn(Option<&str>) -> Result<Arc<dyn IRouteConstraint>> + Send + Sync + 'static,
    {
        self.constraints.insert(name.to_ascii_lowercase(), Arc::new(factory));
        self
    }

    /// `IInlineConstraintResolver.ResolveConstraint`
    pub(crate) fn resolve(&self, reference: &ConstraintReference) -> Result<Constraint> {
        let name = reference.name.to_ascii_lowercase();
        let argument = reference.argument.as_deref();
        match self.constraints.get(&name) {
            Some(factory) => factory(argument),
            None => built_in(&name, argument)?.ok_or_else(|| {
                Exception::invalid_operation(format!(
                    "The constraint reference '{}' could not be resolved to a type. Register the constraint type with \
                     'RouteOptions::add_constraint'.",
                    reference.name
                ))
            }),
        }
    }
}

impl fmt::Debug for RouteOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RouteOptions").field("constraints", &self.constraints.keys()).finish()
    }
}

/// Numbers may carry white space and a sign, like `NumberStyles.Integer`.
fn integer(value: &str) -> Option<i64> {
    value.trim().parse().ok()
}

fn float(value: &str) -> Option<f64> {
    f64::parse(value).ok().filter(|n| n.is_finite())
}

/// UTF-16 length, like `string.Length`.
fn length(value: &str) -> i64 {
    value.encode_utf16().count() as i64
}

/// `FileNameRouteConstraint.IsFileName`: whether the last segment has an
/// extension.
fn is_file_name(value: &str) -> bool {
    let last = value.rsplit('/').next().unwrap_or_default();
    last.split_once('.').is_some_and(|(_, extension)| extension.bytes().any(|b| b != b'.'))
}

/// `RouteOptions.GetDefaultConstraintMap()`
fn built_in(name: &str, argument: Option<&str>) -> Result<Option<Constraint>> {
    let wrong_arguments = |count: &str| {
        Exception::invalid_operation(format!("The route constraint '{name}' takes {count}, as in '{name}(...)'."))
    };
    let numbers = || -> Result<Vec<i64>> {
        argument
            .unwrap_or_default()
            .split(',')
            .map(|n| integer(n).ok_or_else(|| wrong_arguments("whole numbers")))
            .collect()
    };
    let one = || match numbers()?.as_slice() {
        [n] => Ok(*n),
        _ => Err(wrong_arguments("one number")),
    };
    let ordered = |min: i64, max: i64| {
        if min <= max { Ok((min, max)) } else { Err(wrong_arguments("a minimum that is not above its maximum")) }
    };
    let constraint: Constraint = match name {
        "int" => Arc::new(|v: &str| v.trim().parse::<i32>().is_ok()),
        "long" => Arc::new(|v: &str| integer(v).is_some()),
        "bool" => Arc::new(|v: &str| {
            let v = v.trim();
            v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false")
        }),
        "datetime" => Arc::new(|v: &str| DateTime::parse(v).is_ok()),
        "decimal" => Arc::new(|v: &str| {
            !v.contains(['e', 'E']) && float(v).is_some_and(|n| n.abs() <= 79_228_162_514_264_337_593_543_950_335.0)
        }),
        "double" => Arc::new(|v: &str| float(v).is_some()),
        "float" => Arc::new(|v: &str| f32::parse(v).is_ok_and(f32::is_finite)),
        "guid" => Arc::new(|v: &str| Guid::parse(v).is_ok()),
        "alpha" => Arc::new(|v: &str| v.bytes().all(|b| b.is_ascii_alphabetic())),
        "required" => Arc::new(|v: &str| !v.is_empty()),
        "file" => Arc::new(is_file_name),
        "nonfile" => Arc::new(|v: &str| !is_file_name(v)),
        "minlength" => {
            let min = one()?;
            Arc::new(move |v: &str| length(v) >= min)
        }
        "maxlength" => {
            let max = one()?;
            Arc::new(move |v: &str| length(v) <= max)
        }
        "length" => {
            let (min, max) = match numbers()?.as_slice() {
                [exact] => (*exact, *exact),
                [min, max] => ordered(*min, *max)?,
                _ => return Err(wrong_arguments("one or two numbers")),
            };
            Arc::new(move |v: &str| (min..=max).contains(&length(v)))
        }
        "min" => {
            let min = one()?;
            Arc::new(move |v: &str| integer(v).is_some_and(|n| n >= min))
        }
        "max" => {
            let max = one()?;
            Arc::new(move |v: &str| integer(v).is_some_and(|n| n <= max))
        }
        "range" => {
            let (min, max) = match numbers()?.as_slice() {
                [min, max] => ordered(*min, *max)?,
                _ => return Err(wrong_arguments("two numbers")),
            };
            Arc::new(move |v: &str| integer(v).is_some_and(|n| (min..=max).contains(&n)))
        }
        "regex" => {
            let pattern = argument.ok_or_else(|| wrong_arguments("a pattern"))?;
            // `RegexOptions.IgnoreCase`, as .NET's inline regexes have.
            let regex = Regex::new(&format!("(?i:{pattern})")).map_err(|error| {
                Exception::argument(
                    "regexPattern",
                    format!("The route constraint 'regex({pattern})' is invalid: {error}"),
                )
            })?;
            Arc::new(move |v: &str| regex.is_match(v))
        }
        _ => return Ok(None),
    };
    Ok(Some(constraint))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: &str, argument: Option<&str>, yes: &[&str], no: &[&str]) {
        let reference = ConstraintReference { name: name.into(), argument: argument.map(Into::into) };
        let constraint = RouteOptions::default().resolve(&reference).unwrap();
        for value in yes {
            assert!(constraint.matches(value), "{name} should accept {value}");
        }
        for value in no {
            assert!(!constraint.matches(value), "{name} should refuse {value}");
        }
    }

    #[test]
    fn built_in_constraints() {
        check("int", None, &["1", "-5", "2147483647"], &["2147483648", "a", "", "1.0"]);
        check("long", None, &["9223372036854775807"], &["9223372036854775808"]);
        check("BOOL", None, &["true", "FALSE"], &["1", "yes"]);
        check("datetime", None, &["2026-12-24", "2026-12-24T01:02:03"], &["tomorrow"]);
        check("decimal", None, &["49.99", "-1"], &["1e5", "x", "99999999999999999999999999999999"]);
        check("double", None, &["1.5", "1e5"], &["x"]);
        check("float", None, &["1.5"], &["x"]);
        check("guid", None, &["CD2C1638-1638-72D5-1638-DEADBEEF1638"], &["CD2C"]);
        check("alpha", None, &["Rick"], &["R2", "é"]);
        check("minlength", Some("4"), &["abcd", "abcde"], &["abc"]);
        check("maxlength", Some("2"), &["ab"], &["abc"]);
        check("length", Some("3"), &["abc"], &["ab", "abcd"]);
        check("length", Some("1, 2"), &["a", "ab"], &["abc"]);
        check("min", Some("18"), &["18"], &["17", "x"]);
        check("max", Some("-1"), &["-2"], &["0"]);
        check("range", Some("18,120"), &["91"], &["17", "121"]);
        check("regex", Some(r"^\d{3}-[a-z]$"), &["123-X"], &["1234-x"]);
        check("regex", Some("a|b"), &["xay"], &["c"]);
        check("file", None, &["a/b.js"], &["a.b/c", "a", "a."]);
        check("nonfile", None, &["a.b/c", "..."], &["b.js"]);
    }

    #[test]
    fn mistakes_are_reported() {
        let options = RouteOptions::default();
        for (name, argument) in
            [("even", None), ("range", Some("1")), ("range", Some("2,1")), ("min", None), ("regex", Some("("))]
        {
            let reference = ConstraintReference { name: name.into(), argument: argument.map(Into::into) };
            assert!(options.resolve(&reference).is_err(), "{name}");
        }
    }
}
