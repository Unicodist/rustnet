//! Log states: the structured payload of a log entry or scope.

use crate::template::{MessageTemplate, ParsedTemplate, TemplateValues};
use crate::{LogValue, OwnedLogValue};
use std::fmt;
use std::sync::Arc;

/// The name .NET gives the template text among a state's properties.
pub const ORIGINAL_FORMAT: &str = "{OriginalFormat}";

/// The `TState` of `ILogger.Log<TState>` and `BeginScope<TState>`: a value
/// that formats to the message (`Display`, the `formatter` of .NET) and
/// exposes structured properties (`IReadOnlyList<KeyValuePair<string, object?>>`).
///
/// Template states list one property per hole, then
/// [`{OriginalFormat}`](ORIGINAL_FORMAT) with the template text, exactly as
/// .NET does, so structured providers can group entries by template.
pub trait LogState: fmt::Display {
    /// The number of structured properties.
    fn property_count(&self) -> usize {
        0
    }

    /// The property at `index`, as a name and value.
    fn property(&self, index: usize) -> Option<(&str, LogValue<'_>)> {
        let _ = index;
        None
    }
}

impl dyn LogState + '_ {
    /// Iterates the structured properties.
    pub fn properties(&self) -> impl Iterator<Item = (&str, LogValue<'_>)> + '_ {
        (0..self.property_count()).filter_map(move |i| self.property(i))
    }

    /// The value of the property named `name`.
    pub fn get(&self, name: &str) -> Option<LogValue<'_>> {
        self.properties().find(|(n, _)| *n == name).map(|(_, v)| v)
    }
}

impl dyn LogState + Send + Sync + '_ {
    /// Iterates the structured properties.
    pub fn properties(&self) -> impl Iterator<Item = (&str, LogValue<'_>)> + '_ {
        (self as &dyn LogState).properties()
    }

    /// The value of the property named `name`.
    pub fn get(&self, name: &str) -> Option<LogValue<'_>> {
        (self as &dyn LogState).get(name)
    }
}

/// A plain message has no properties.
impl LogState for str {}
impl LogState for String {}
impl<T: LogState + ?Sized> LogState for &T {
    fn property_count(&self) -> usize {
        (**self).property_count()
    }
    fn property(&self, index: usize) -> Option<(&str, LogValue<'_>)> {
        (**self).property(index)
    }
}

fn template_property<'s, V: TemplateValues + ?Sized>(
    template: &MessageTemplate<'s>,
    values: &'s V,
    index: usize,
) -> Option<(&'s str, LogValue<'s>)> {
    let holes = template.hole_count();
    if index < holes {
        let name = template.hole_name(index)?;
        Some((name, values.value(index).unwrap_or(LogValue::Null)))
    } else if index == holes {
        Some((ORIGINAL_FORMAT, LogValue::Str(template.text())))
    } else {
        None
    }
}

fn format_template<V: TemplateValues + ?Sized>(
    template: &MessageTemplate<'_>,
    values: &V,
    has_values: bool,
    f: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    // .NET writes a template given no arguments verbatim, braces included.
    if !has_values {
        return f.write_str(template.text());
    }
    template.format(f, values)
}

/// `FormattedLogValues`: a template and its values, borrowed for the
/// duration of one log call. This is what the log macros pass to
/// [`ILogger::log`](crate::ILogger::log).
pub struct FormattedLogValues<'a> {
    template: MessageTemplate<'a>,
    values: &'a [LogValue<'a>],
}

impl<'a> FormattedLogValues<'a> {
    /// Pairs a template with its values (by position).
    pub fn new(template: MessageTemplate<'a>, values: &'a [LogValue<'a>]) -> Self {
        Self { template, values }
    }

    /// The template.
    pub fn template(&self) -> MessageTemplate<'a> {
        self.template
    }
}

impl fmt::Display for FormattedLogValues<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        format_template(&self.template, self.values, !self.values.is_empty(), f)
    }
}

impl LogState for FormattedLogValues<'_> {
    fn property_count(&self) -> usize {
        self.template.hole_count() + 1
    }
    fn property(&self, index: usize) -> Option<(&str, LogValue<'_>)> {
        template_property(&self.template, self.values, index)
    }
}

#[derive(Debug, Clone)]
enum OwnedTemplate {
    Static(&'static MessageTemplate<'static>),
    Parsed(Arc<ParsedTemplate>),
}

/// The owned form of [`FormattedLogValues`], used for scopes, which outlive
/// the call that begins them.
#[derive(Debug, Clone)]
pub struct OwnedFormattedLogValues {
    template: OwnedTemplate,
    values: Box<[OwnedLogValue]>,
}

impl OwnedFormattedLogValues {
    /// A state for a compile-time template.
    pub fn from_static(template: &'static MessageTemplate<'static>, values: &[LogValue<'_>]) -> Self {
        Self { template: OwnedTemplate::Static(template), values: values.iter().map(|v| (*v).into()).collect() }
    }

    /// A state for a run-time template (parsed through the cache).
    pub fn parse(template: &str, values: &[LogValue<'_>]) -> Self {
        Self {
            template: OwnedTemplate::Parsed(ParsedTemplate::cached(template)),
            values: values.iter().map(|v| (*v).into()).collect(),
        }
    }

    fn template(&self) -> MessageTemplate<'_> {
        match &self.template {
            OwnedTemplate::Static(t) => **t,
            OwnedTemplate::Parsed(t) => t.as_template(),
        }
    }
}

impl fmt::Display for OwnedFormattedLogValues {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        format_template(&self.template(), &*self.values, !self.values.is_empty(), f)
    }
}

impl LogState for OwnedFormattedLogValues {
    fn property_count(&self) -> usize {
        self.template().hole_count() + 1
    }
    fn property(&self, index: usize) -> Option<(&str, LogValue<'_>)> {
        template_property(&self.template(), &*self.values, index)
    }
}

/// A scope state from explicit name/value pairs: the
/// `BeginScope(new Dictionary<string, object> { ... })` idiom. Formats as
/// `Name:Value, Name:Value`.
#[derive(Debug, Clone, Default)]
pub struct LogProperties {
    properties: Vec<(Box<str>, OwnedLogValue)>,
}

impl LogProperties {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a property.
    pub fn with(mut self, name: impl Into<Box<str>>, value: impl crate::ToLogValue) -> Self {
        self.properties.push((name.into(), value.to_log_value().into()));
        self
    }

    /// Adds a property.
    pub fn add(&mut self, name: impl Into<Box<str>>, value: impl crate::ToLogValue) -> &mut Self {
        self.properties.push((name.into(), value.to_log_value().into()));
        self
    }
}

impl fmt::Display for LogProperties {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, (name, value)) in self.properties.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{name}:{value}")?;
        }
        Ok(())
    }
}

impl LogState for LogProperties {
    fn property_count(&self) -> usize {
        self.properties.len()
    }
    fn property(&self, index: usize) -> Option<(&str, LogValue<'_>)> {
        self.properties.get(index).map(|(n, v)| (&**n, v.as_log_value()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatted_values_expose_properties_and_original_format() {
        let parsed = ParsedTemplate::parse("User {Name} is {Age}");
        let values = [LogValue::Str("ann"), LogValue::I32(30)];
        let state = FormattedLogValues::new(parsed.as_template(), &values);
        assert_eq!(state.to_string(), "User ann is 30");
        let state: &dyn LogState = &state;
        let props: Vec<_> = state.properties().map(|(n, v)| (n.to_owned(), v.to_string())).collect();
        assert_eq!(
            props,
            [
                ("Name".into(), "ann".into()),
                ("Age".into(), "30".into()),
                (ORIGINAL_FORMAT.into(), "User {Name} is {Age}".into())
            ]
        );
        assert_eq!(state.get("Age").and_then(|v| v.as_i128()), Some(30));
    }

    #[test]
    fn no_values_writes_the_template_verbatim() {
        let parsed = ParsedTemplate::parse("{{x}} {Y}");
        assert_eq!(FormattedLogValues::new(parsed.as_template(), &[]).to_string(), "{{x}} {Y}");
    }

    #[test]
    fn owned_states_and_properties() {
        let owned = OwnedFormattedLogValues::parse("Order {Id}", &[LogValue::U64(5)]);
        assert_eq!(owned.to_string(), "Order 5");
        assert_eq!(owned.property_count(), 2);
        let props = LogProperties::new().with("TraceId", "abc").with("Attempt", 2);
        assert_eq!(props.to_string(), "TraceId:abc, Attempt:2");
        assert_eq!(props.property(1).map(|(n, v)| (n.to_owned(), v.as_i128())), Some(("Attempt".into(), Some(2))));
    }
}
