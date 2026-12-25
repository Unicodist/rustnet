//! Finds the endpoint for a path: a state machine over path segments, like
//! .NET's `DfaMatcher`.

use crate::RouteOptions;
use crate::constraints::IRouteConstraint;
use crate::pattern::{Parameter, Part, RoutePattern, Segment};
use rustnet_aspnetcore_http::{Endpoint, RouteValueDictionary};
use rustnet_system::{Exception, ExceptionKind, Result};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

/// A route ready to match.
pub(crate) struct Route {
    pub pattern: RoutePattern,
    /// Upper case; `None` accepts every method.
    pub methods: Option<Vec<String>>,
    pub order: i32,
    pub endpoint: Arc<Endpoint>,
}

/// What a path and method lead to.
pub(crate) enum Match<'m> {
    /// No route has this path.
    None,
    Endpoint(&'m Arc<Endpoint>, RouteValueDictionary),
    /// Routes have this path, but for the methods in `allow`.
    MethodNotAllowed {
        allow: String,
    },
}

pub(crate) struct Matcher {
    candidates: Vec<Candidate>,
    states: Vec<State>,
}

struct Candidate {
    segments: Vec<Segment>,
    /// By position among the pattern's parameters.
    constraints: Vec<Vec<Arc<dyn IRouteConstraint>>>,
    methods: Option<Vec<String>>,
    /// `AcceptCorsPreflight`: whether the endpoint has CORS metadata, so that
    /// an `OPTIONS` request that asks for one of `methods` is for it.
    accepts_preflight: bool,
    rank: Rank,
    endpoint: Arc<Endpoint>,
}

/// `EndpointComparer`: the order, then how specific the template is, then
/// endpoints that name their methods before those that don't.
#[derive(PartialEq, Eq, PartialOrd, Ord, Clone)]
struct Rank(i32, Vec<u8>, bool);

/// The routes that can still match after some number of segments.
#[derive(Default)]
struct State {
    /// Where a segment equal to some route's literal leads. Keys are folded.
    literals: Literals,
    /// Where any other segment leads.
    otherwise: Option<u32>,
    /// The candidates that match if the path ends here, best first.
    accepts: Vec<u32>,
}

#[derive(Default)]
enum Literals {
    #[default]
    None,
    Few(Vec<(Box<str>, u32)>),
    Many(HashMap<Box<str>, u32>),
}

/// A case-insensitive key.
fn fold(text: &str) -> String {
    if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        text.chars().flat_map(char::to_uppercase).flat_map(char::to_lowercase).collect()
    }
}

impl Literals {
    fn new(entries: Vec<(Box<str>, u32)>) -> Self {
        match entries.len() {
            0 => Self::None,
            1..=4 => Self::Few(entries),
            _ => Self::Many(entries.into_iter().collect()),
        }
    }

    fn get(&self, segment: &str) -> Option<u32> {
        match self {
            Self::None => None,
            Self::Few(entries) if segment.is_ascii() => {
                entries.iter().find(|(key, _)| key.eq_ignore_ascii_case(segment)).map(|(_, state)| *state)
            }
            Self::Few(entries) => {
                let folded = fold(segment);
                entries.iter().find(|(key, _)| **key == folded).map(|(_, state)| *state)
            }
            Self::Many(map) => {
                let is_folded = segment.bytes().all(|b| b.is_ascii() && !b.is_ascii_uppercase());
                if is_folded { map.get(segment).copied() } else { map.get(fold(segment).as_str()).copied() }
            }
        }
    }
}

/// A route and how many of its segments have matched.
type Item = (u32, u32);

impl Matcher {
    pub fn new(routes: Vec<Route>, options: &RouteOptions) -> Result<Self> {
        let mut candidates = Vec::with_capacity(routes.len());
        for route in routes {
            let constraints = route
                .pattern
                .parameters()
                .map(|parameter| parameter.constraints.iter().map(|c| options.resolve(c)).collect())
                .collect::<Result<_>>()
                .map_err(|error| {
                    Exception::invalid_operation(format!(
                        "An error occurred while creating the route with pattern '{}'.",
                        route.pattern
                    ))
                    .with_inner(error)
                })?;
            let rank = Rank(
                route.order,
                route.pattern.segments.iter().map(Segment::precedence).collect(),
                route.methods.is_none(),
            );
            candidates.push(Candidate {
                segments: route.pattern.segments,
                constraints,
                methods: route.methods,
                accepts_preflight: route.endpoint.metadata().cors().is_some(),
                rank,
                endpoint: route.endpoint,
            });
        }
        // Stable: equally ranked routes stay in the order they were mapped.
        candidates.sort_by(|a, b| a.rank.cmp(&b.rank));
        let mut matcher = Self { candidates, states: Vec::new() };
        let start = (0..matcher.candidates.len() as u32).map(|i| (i, 0)).collect();
        matcher.build(start);
        Ok(matcher)
    }

    /// Builds every state reachable from `start` (state 0).
    fn build(&mut self, start: Vec<Item>) {
        let mut known: HashMap<Vec<Item>, u32> = HashMap::from([(start.clone(), 0)]);
        let mut pending = vec![(0u32, start)];
        self.states.push(State::default());
        while let Some((id, items)) = pending.pop() {
            let mut intern = |items: Vec<Item>, states: &mut Vec<State>| {
                *known.entry(items).or_insert_with_key(|items| {
                    states.push(State::default());
                    pending.push((states.len() as u32 - 1, items.clone()));
                    states.len() as u32 - 1
                })
            };
            // What a segment that is no route's literal leads to.
            let after = |literal: Option<&str>| -> Vec<Item> {
                items
                    .iter()
                    .filter_map(|&(route, position)| {
                        let segment = self.candidates[route as usize].segments.get(position as usize)?;
                        match segment.simple() {
                            Some(Part::Literal(text)) => {
                                (literal.is_some_and(|l| l == fold(text))).then_some((route, position + 1))
                            }
                            Some(Part::Parameter(p)) if p.catch_all => Some((route, position)),
                            _ => Some((route, position + 1)),
                        }
                    })
                    .collect()
            };
            let mut keys: Vec<String> = items
                .iter()
                .filter_map(|&(route, position)| {
                    match self.candidates[route as usize].segments.get(position as usize)?.simple()? {
                        Part::Literal(text) => Some(fold(text)),
                        Part::Parameter(_) => None,
                    }
                })
                .collect();
            keys.sort_unstable();
            keys.dedup();
            let literals = keys.into_iter().map(|key| {
                let next = after(Some(&key));
                (key.into_boxed_str(), next)
            });
            let literals: Vec<_> = literals.collect();
            let otherwise = after(None);
            let accepts = items
                .iter()
                .filter(|&&(route, position)| {
                    self.candidates[route as usize].segments[position as usize..].iter().all(Segment::can_be_missing)
                })
                .map(|&(route, _)| route)
                .collect();
            let literals = literals.into_iter().map(|(key, next)| (key, intern(next, &mut self.states))).collect();
            let otherwise = (!otherwise.is_empty()).then(|| intern(otherwise, &mut self.states));
            self.states[id as usize] = State { literals: Literals::new(literals), otherwise, accepts };
        }
    }

    /// The endpoint for `path` and `method`. `preflight_method` says which
    /// method a CORS preflight request asks for, if this is one.
    pub fn find(
        &self,
        path: &str,
        method: &str,
        preflight_method: impl FnOnce() -> Option<String>,
    ) -> Result<Match<'_>> {
        let mut segments = PathSegments::new(path);
        let mut state = &self.states[0];
        for range in segments.iter_ranges() {
            match state.literals.get(&path[range]).or(state.otherwise) {
                Some(next) => state = &self.states[next as usize],
                None => return Ok(Match::None),
            }
        }
        if state.accepts.is_empty() {
            return Ok(Match::None);
        }

        let candidates = || state.accepts.iter().map(|&i| &self.candidates[i as usize]);
        // As in .NET, a preflight request only looks for endpoints with CORS
        // metadata where there are any.
        let preflight =
            if candidates().any(|candidate| candidate.accepts_preflight) { preflight_method() } else { None };
        let method = preflight.as_deref().unwrap_or(method);
        let mut wrong_method = true;
        let mut found: Option<(&Candidate, RouteValueDictionary)> = None;
        for candidate in candidates() {
            if let Some(methods) = &candidate.methods {
                if (preflight.is_some() && !candidate.accepts_preflight)
                    || !methods.iter().any(|m| m.eq_ignore_ascii_case(method))
                {
                    continue;
                }
            }
            wrong_method = false;
            if let Some((best, _)) = &found {
                if best.rank != candidate.rank {
                    break;
                }
            }
            let Some(values) = candidate.capture(path, &mut segments) else { continue };
            if let Some((best, _)) = &found {
                return Err(Exception::of_kind(
                    ExceptionKind::Custom("Microsoft.AspNetCore.Routing.Matching.AmbiguousMatchException".into()),
                    format!(
                        "The request matched multiple endpoints. Matches: {}, {}",
                        best.endpoint, candidate.endpoint
                    ),
                ));
            }
            found = Some((candidate, values));
        }
        if let Some((candidate, values)) = found {
            return Ok(Match::Endpoint(&candidate.endpoint, values));
        }
        if !wrong_method || preflight.is_some() {
            return Ok(Match::None);
        }
        let mut allow: Vec<&str> =
            candidates().flat_map(|candidate| candidate.methods.iter().flatten()).map(String::as_str).collect();
        allow.sort_unstable();
        allow.dedup();
        Ok(Match::MethodNotAllowed { allow: allow.join(", ") })
    }
}

/// The positions of a path's segments, collected when first needed: most
/// routes have no parameters to capture.
struct PathSegments<'p> {
    path: &'p str,
    ranges: Option<Vec<Range<usize>>>,
}

impl<'p> PathSegments<'p> {
    fn new(path: &'p str) -> Self {
        Self { path, ranges: None }
    }

    /// The segments, without the empty one after a trailing slash.
    fn iter_ranges(&self) -> impl Iterator<Item = Range<usize>> + use<'p> {
        let path = self.path;
        let mut start = usize::from(path.starts_with('/'));
        std::iter::from_fn(move || {
            if start >= path.len() {
                return None;
            }
            let end = path[start..].find('/').map_or(path.len(), |i| start + i);
            let range = start..end;
            start = end + 1;
            Some(range)
        })
    }

    fn get(&mut self, index: usize) -> Option<Range<usize>> {
        if self.ranges.is_none() {
            self.ranges = Some(self.iter_ranges().collect());
        }
        self.ranges.as_ref()?.get(index).cloned()
    }
}

impl Candidate {
    /// The route values, or `None` if a constraint refuses one.
    fn capture(&self, path: &str, segments: &mut PathSegments<'_>) -> Option<RouteValueDictionary> {
        let mut values = RouteValueDictionary::new();
        let mut index = 0; // among the parameters
        for (position, segment) in self.segments.iter().enumerate() {
            match segment.simple() {
                Some(Part::Literal(_)) => {}
                Some(Part::Parameter(parameter)) => {
                    let range = segments.get(position);
                    let value = if parameter.catch_all {
                        range.map(|range| &path[range.start..]).filter(|value| !value.is_empty())
                    } else {
                        let value = range.map(|range| &path[range]);
                        if value.is_some_and(str::is_empty) {
                            return None; // "/a//b"
                        }
                        value
                    };
                    self.set(&mut values, parameter, index, value)?;
                    index += 1;
                }
                None => {
                    let text = &path[segments.get(position)?];
                    let mut captured = match_complex(&segment.parts, text)?.into_iter().rev();
                    for part in &segment.parts {
                        if let Part::Parameter(parameter) = part {
                            self.set(&mut values, parameter, index, captured.next())?;
                            index += 1;
                        }
                    }
                }
            }
        }
        Some(values)
    }

    fn set(
        &self,
        values: &mut RouteValueDictionary,
        parameter: &Parameter,
        index: usize,
        value: Option<&str>,
    ) -> Option<()> {
        match (value, &parameter.default) {
            (Some(value), _) => {
                if !self.constraints[index].iter().all(|constraint| constraint.matches(value)) {
                    return None;
                }
                values.set(parameter.name.clone(), value);
            }
            (None, Some(default)) => values.set(parameter.name.clone(), default.as_str()),
            (None, None) => {}
        }
        Some(())
    }
}

/// `RoutePatternMatcher.MatchComplexSegment`: matches a segment of several
/// parts such as `{name}.{ext?}`. Literals are found from the right, so
/// earlier parameters take as much as they can. Returns the parameters'
/// values from last to first.
fn match_complex<'t>(parts: &[Part], text: &'t str) -> Option<Vec<&'t str>> {
    if let Some(values) = match_parts(parts, text) {
        return Some(values);
    }
    // Without the optional parameter, and the period before it.
    let [rest @ .., Part::Literal(separator), Part::Parameter(Parameter { optional: true, .. })] = parts else {
        return None;
    };
    if text.ends_with('.') {
        return None;
    }
    let mut rest = rest.to_vec();
    let kept = &separator[..separator.len() - 1];
    if !kept.is_empty() {
        rest.push(Part::Literal(kept.to_owned()));
    }
    match_parts(&rest, text)
}

fn match_parts<'t>(parts: &[Part], text: &'t str) -> Option<Vec<&'t str>> {
    let mut values = Vec::new();
    let mut end = text.len();
    let mut parameter_waits = false;
    for part in parts.iter().rev() {
        match part {
            Part::Parameter(_) => parameter_waits = true,
            Part::Literal(literal) => {
                let start = if parameter_waits {
                    // Leave the parameter at least one character.
                    let last = text[..end].char_indices().next_back()?.0;
                    rfind_ignore_case(&text[..last], literal)?
                } else {
                    let start = end.checked_sub(literal.len())?;
                    text.as_bytes()[start..end].eq_ignore_ascii_case(literal.as_bytes()).then_some(start)?
                };
                if parameter_waits {
                    values.push(&text[start + literal.len()..end]);
                    parameter_waits = false;
                }
                end = start;
            }
        }
    }
    if parameter_waits {
        values.push(&text[..end]);
        return (end > 0).then_some(values);
    }
    (end == 0).then_some(values)
}

fn rfind_ignore_case(text: &str, literal: &str) -> Option<usize> {
    // A match of whole characters starts and ends at character boundaries.
    text.as_bytes().windows(literal.len()).rposition(|window| window.eq_ignore_ascii_case(literal.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_aspnetcore_http::{EnableCorsAttribute, EndpointMetadataCollection};

    fn matcher(routes: &[&str]) -> Matcher {
        let routes = routes
            .iter()
            .map(|route| {
                let (method, pattern) = route.split_once(' ').unwrap();
                // "GET+" accepts preflight requests.
                let mut metadata = EndpointMetadataCollection::new();
                if method.ends_with('+') {
                    metadata.add(EnableCorsAttribute::new());
                }
                let method = method.trim_end_matches('+');
                Route {
                    pattern: RoutePattern::parse(pattern).unwrap(),
                    methods: (method != "*").then(|| method.split(',').map(str::to_owned).collect()),
                    order: 0,
                    endpoint: Arc::new(Endpoint::new(None, metadata, *route)),
                }
            })
            .collect();
        Matcher::new(routes, &RouteOptions::default()).unwrap()
    }

    /// `"{display name} {values}"`, or what else happened.
    /// The method `CORS GET` is a preflight request for `GET`.
    fn find(matcher: &Matcher, method: &str, path: &str) -> String {
        let (method, preflight) = match method.strip_prefix("CORS ") {
            Some(requested) => ("OPTIONS", Some(requested.to_owned())),
            None => (method, None),
        };
        match matcher.find(path, method, || preflight) {
            Err(error) => error.kind().name().to_owned(),
            Ok(Match::None) => "404".to_owned(),
            Ok(Match::MethodNotAllowed { allow }) => format!("405 {allow}"),
            Ok(Match::Endpoint(endpoint, values)) => {
                let values: Vec<_> = values.iter().map(|(name, value)| format!(" {name}={value}")).collect();
                format!("{endpoint}{}", values.concat())
            }
        }
    }

    #[test]
    fn literals_beat_parameters_beat_catch_alls() {
        let m = matcher(&[
            "GET /users/{id}",
            "GET /users/{*rest}",
            "GET /users/{id:int}",
            "GET /users/me",
            "GET /",
            "GET /users/{id}/orders/{order}",
        ]);
        assert_eq!(find(&m, "GET", "/users/ME"), "GET /users/me");
        assert_eq!(find(&m, "GET", "/users/7"), "GET /users/{id:int} id=7");
        assert_eq!(find(&m, "GET", "/users/ann/"), "GET /users/{id} id=ann");
        assert_eq!(find(&m, "GET", "/users/a/b//c/"), "GET /users/{*rest} rest=a/b//c/");
        assert_eq!(find(&m, "GET", "/users"), "GET /users/{*rest}");
        assert_eq!(find(&m, "GET", "/users/me/orders/3"), "GET /users/{id}/orders/{order} id=me order=3");
        assert_eq!(find(&m, "GET", "/"), "GET /");
        assert_eq!(find(&m, "GET", ""), "GET /");
        assert_eq!(find(&m, "GET", "/nope"), "404");
        assert_eq!(find(&m, "GET", "//"), "404");
    }

    #[test]
    fn methods() {
        let m = matcher(&["GET /a", "POST,PUT /a", "* /a", "DELETE /b", "GET /b/{id:int}", "GET /b"]);
        assert_eq!(find(&m, "get", "/a"), "GET /a");
        assert_eq!(find(&m, "PUT", "/a"), "POST,PUT /a");
        assert_eq!(find(&m, "PATCH", "/a"), "* /a");
        assert_eq!(find(&m, "HEAD", "/b"), "405 DELETE, GET");
        assert_eq!(find(&m, "POST", "/b/x"), "405 GET");
        assert_eq!(find(&m, "GET", "/b/x"), "404");
    }

    #[test]
    fn preflight_requests() {
        let m = matcher(&[
            "GET+ /a",
            "POST /a",
            "OPTIONS /a",
            "GET+ /b",
            "* /b",
            "GET /c",
            "GET+ /d/{id:int}",
            "PUT+ /d/{id}",
            "GET+ /d/{id}",
        ]);
        assert_eq!(find(&m, "CORS get", "/a"), "GET+ /a");
        // Not the endpoint for OPTIONS, nor 405.
        assert_eq!(find(&m, "CORS POST", "/a"), "404");
        assert_eq!(find(&m, "OPTIONS", "/a"), "OPTIONS /a");
        assert_eq!(find(&m, "CORS GET", "/b"), "GET+ /b");
        assert_eq!(find(&m, "CORS PUT", "/b"), "* /b");
        assert_eq!(find(&m, "CORS GET", "/c"), "405 GET");
        assert_eq!(find(&m, "CORS GET", "/d/5"), "GET+ /d/{id:int} id=5");
        assert_eq!(find(&m, "CORS GET", "/d/x"), "GET+ /d/{id} id=x");
        assert_eq!(find(&m, "CORS PUT", "/d/5"), "PUT+ /d/{id} id=5");
        assert_eq!(find(&m, "OPTIONS", "/d/5"), "405 GET, PUT");
    }

    #[test]
    fn optional_and_default_values() {
        let m = matcher(&["GET /{controller=Home}/{action=Index}/{id?}", "GET /a/{x?}"]);
        assert_eq!(find(&m, "GET", "/"), "GET /{controller=Home}/{action=Index}/{id?} controller=Home action=Index");
        assert_eq!(
            find(&m, "GET", "/s/list/4"),
            "GET /{controller=Home}/{action=Index}/{id?} controller=s action=list id=4"
        );
        assert_eq!(find(&m, "GET", "/a"), "GET /a/{x?}");
        assert_eq!(find(&m, "GET", "/a/"), "GET /a/{x?}");
        assert_eq!(find(&m, "GET", "/a//"), "404");
    }

    #[test]
    fn segments_of_several_parts() {
        let m = matcher(&["GET /f/{name}.{ext?}", "GET /v{major}.{minor}/x", "GET /{a}-{b}", "GET /é{x}é"]);
        assert_eq!(find(&m, "GET", "/f/a.tar.gz"), "GET /f/{name}.{ext?} name=a.tar ext=gz");
        assert_eq!(find(&m, "GET", "/f/readme"), "GET /f/{name}.{ext?} name=readme");
        assert_eq!(find(&m, "GET", "/f/readme."), "404");
        assert_eq!(find(&m, "GET", "/f/.x"), "GET /f/{name}.{ext?} name=.x");
        assert_eq!(find(&m, "GET", "/V1.2/X"), "GET /v{major}.{minor}/x major=1 minor=2");
        assert_eq!(find(&m, "GET", "/a-b-c"), "GET /{a}-{b} a=a-b b=c");
        assert_eq!(find(&m, "GET", "/a-"), "404");
        assert_eq!(find(&m, "GET", "/éüé"), "GET /é{x}é x=ü");
        assert_eq!(find(&m, "GET", "/éé"), "404");
    }

    #[test]
    fn equal_routes_are_ambiguous() {
        let m = matcher(&["GET /{a}", "GET /{b}", "GET /{c:int}"]);
        assert_eq!(find(&m, "GET", "/x"), "AmbiguousMatchException");
        assert_eq!(find(&m, "GET", "/1"), "GET /{c:int} c=1");
    }

    #[test]
    fn many_literals_and_unicode_case() {
        let routes: Vec<String> = (0..20).map(|i| format!("GET /R{i}/{{id}}")).chain(["GET /ÉTÉ".into()]).collect();
        let m = matcher(&routes.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(find(&m, "GET", "/r13/5"), "GET /R13/{id} id=5");
        assert_eq!(find(&m, "GET", "/été"), "GET /ÉTÉ");
    }
}
