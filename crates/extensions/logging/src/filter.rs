//! `LoggerFilterOptions`, `LoggerFilterRule` and the rule selection
//! algorithm of .NET's `LoggerRuleSelector`.

use rustnet_extensions_logging_abstractions::LogLevel;
use rustnet_system::{Exception, Result};
use std::fmt;
use std::sync::Arc;

/// A filter delegate: `(providerTypeName, categoryName, logLevel) => bool`.
pub type LogFilter = Arc<dyn Fn(Option<&str>, Option<&str>, LogLevel) -> bool + Send + Sync>;

/// `LoggerFilterRule`: one filter, applying to a provider and/or a
/// category prefix.
#[derive(Clone)]
pub struct LoggerFilterRule {
    provider_name: Option<String>,
    category_name: Option<String>,
    log_level: Option<LogLevel>,
    filter: Option<LogFilter>,
}

impl LoggerFilterRule {
    /// `new LoggerFilterRule(providerName, categoryName, logLevel, filter)`.
    ///
    /// `category_name` is a prefix, optionally with one `*` wildcard
    /// (`"MyApp.*.Data"`), matched ignoring ASCII case. A provider name is
    /// a provider's full type name or its alias (`"Console"`).
    pub fn new(
        provider_name: Option<impl Into<String>>,
        category_name: Option<impl Into<String>>,
        log_level: Option<LogLevel>,
        filter: Option<LogFilter>,
    ) -> Self {
        Self {
            provider_name: provider_name.map(Into::into),
            category_name: category_name.map(Into::into),
            log_level,
            filter,
        }
    }

    /// `ProviderName`
    pub fn provider_name(&self) -> Option<&str> {
        self.provider_name.as_deref()
    }
    /// `CategoryName`
    pub fn category_name(&self) -> Option<&str> {
        self.category_name.as_deref()
    }
    /// `LogLevel`
    pub fn log_level(&self) -> Option<LogLevel> {
        self.log_level
    }
    /// `Filter`
    pub fn filter(&self) -> Option<&LogFilter> {
        self.filter.as_ref()
    }

    /// Fails with `InvalidOperationException` when the category has more
    /// than one wildcard, as .NET does when the rule is first used.
    pub fn validate(&self) -> Result<()> {
        if let Some(category) = self.category_name.as_ref().filter(|c| c.matches('*').count() > 1) {
            return Err(Exception::invalid_operation(format!(
                "Only one wildcard character is allowed in category name. (Rule category: '{category}')"
            )));
        }
        Ok(())
    }
}

/// `ToString()`: `ProviderName: '..', CategoryName: '..', LogLevel: '..', Filter: '..'`.
impl fmt::Display for LoggerFilterRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ProviderName: '{}', CategoryName: '{}', LogLevel: '{}', Filter: '{}'",
            self.provider_name.as_deref().unwrap_or(""),
            self.category_name.as_deref().unwrap_or(""),
            self.log_level.map(LogLevel::name).unwrap_or(""),
            if self.filter.is_some() { "Func" } else { "" },
        )
    }
}

impl fmt::Debug for LoggerFilterRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LoggerFilterRule({self})")
    }
}

/// `LoggerFilterOptions`: the minimum level, the rules and whether scopes
/// are captured. `add_logging` configures it; with configuration binding,
/// the `Logging` section fills the rules.
#[derive(Clone, Debug)]
pub struct LoggerFilterOptions {
    /// `MinLevel`: the level used when no rule applies. `Trace` by default;
    /// `add_logging` sets `Information`.
    pub min_level: LogLevel,
    /// `CaptureScopes`: whether scopes are passed to providers. `true` by default.
    pub capture_scopes: bool,
    /// `Rules`
    pub rules: Vec<LoggerFilterRule>,
}

impl Default for LoggerFilterOptions {
    fn default() -> Self {
        Self { min_level: LogLevel::Trace, capture_scopes: true, rules: Vec::new() }
    }
}

impl LoggerFilterOptions {
    /// Checks every rule (see [`LoggerFilterRule::validate`]).
    pub fn validate(&self) -> Result<()> {
        self.rules.iter().try_for_each(LoggerFilterRule::validate)
    }
}

fn starts_with_ignore_case(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

fn ends_with_ignore_case(s: &str, suffix: &str) -> bool {
    s.len() >= suffix.len() && s.as_bytes()[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
}

/// `LoggerRuleSelector.IsBetter`.
fn is_better(rule: &LoggerFilterRule, current: Option<&LoggerFilterRule>, logger: &str, category: &str) -> bool {
    if rule.provider_name.as_deref().is_some_and(|provider| provider != logger) {
        return false;
    }
    if let Some(rule_category) = &rule.category_name {
        let (prefix, suffix) = match rule_category.find('*') {
            Some(i) => (&rule_category[..i], &rule_category[i + 1..]),
            None => (rule_category.as_str(), ""),
        };
        // Like .NET, prefix and suffix are matched independently (they may overlap).
        if !starts_with_ignore_case(category, prefix) || !ends_with_ignore_case(category, suffix) {
            return false;
        }
    }
    match current {
        Some(c) if c.provider_name.is_some() => {
            if rule.provider_name.is_none() {
                return false;
            }
        }
        _ => {
            if rule.provider_name.is_some() {
                return true;
            }
        }
    }
    if let Some(current_category) = current.and_then(|c| c.category_name.as_ref()) {
        match &rule.category_name {
            None => return false,
            Some(rule_category) if current_category.len() > rule_category.len() => return false,
            _ => {}
        }
    }
    true
}

/// `LoggerRuleSelector.Select`: the minimum level and filter that apply to
/// `category` on the provider with `provider_type_name` (and `alias`).
/// The last of equally specific rules wins.
pub(crate) fn select(
    options: &LoggerFilterOptions,
    provider_type_name: &str,
    alias: Option<&str>,
    category: &str,
) -> (Option<LogLevel>, Option<LogFilter>) {
    let mut current: Option<&LoggerFilterRule> = None;
    for rule in &options.rules {
        if rule.validate().is_err() {
            continue;
        }
        if is_better(rule, current, provider_type_name, category)
            || alias.is_some_and(|a| !a.is_empty() && is_better(rule, current, a, category))
        {
            current = Some(rule);
        }
    }
    match current {
        Some(rule) => (rule.log_level, rule.filter.clone()),
        None => (Some(options.min_level), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(provider: Option<&str>, category: Option<&str>, level: LogLevel) -> LoggerFilterRule {
        LoggerFilterRule::new(provider, category, Some(level), None)
    }

    fn level(options: &LoggerFilterOptions, provider: &str, alias: Option<&str>, category: &str) -> Option<LogLevel> {
        select(options, provider, alias, category).0
    }

    #[test]
    fn longest_category_prefix_wins_and_provider_rules_beat_general_ones() {
        let options = LoggerFilterOptions {
            min_level: LogLevel::Information,
            rules: vec![
                rule(None, Some("Microsoft"), LogLevel::Warning),
                rule(None, Some("Microsoft.Hosting.Lifetime"), LogLevel::Information),
                rule(Some("Console"), Some("Microsoft"), LogLevel::Error),
                rule(None, Some("app::db"), LogLevel::Debug),
            ],
            ..Default::default()
        };
        assert_eq!(level(&options, "x::Debug", None, "Other"), Some(LogLevel::Information));
        assert_eq!(level(&options, "x::Debug", None, "Microsoft.AspNetCore"), Some(LogLevel::Warning));
        assert_eq!(level(&options, "x::Debug", None, "microsoft.hosting.lifetime"), Some(LogLevel::Information));
        assert_eq!(level(&options, "x::Console", Some("Console"), "Microsoft.Hosting.Lifetime"), Some(LogLevel::Error));
        assert_eq!(level(&options, "x::Console", Some("Console"), "app::db::pool"), Some(LogLevel::Debug));
    }

    #[test]
    fn wildcards_and_last_rule_wins() {
        let options = LoggerFilterOptions {
            rules: vec![
                rule(None, Some("App.*.Data"), LogLevel::Error),
                rule(None, Some("App"), LogLevel::Warning),
                rule(None, Some("App"), LogLevel::Critical),
                rule(None, Some("A*B*C"), LogLevel::Trace),
            ],
            ..Default::default()
        };
        assert_eq!(level(&options, "p", None, "App.Orders.Data"), Some(LogLevel::Error));
        assert_eq!(level(&options, "p", None, "App.Orders.Web"), Some(LogLevel::Critical));
        assert_eq!(level(&options, "p", None, "ABC"), Some(LogLevel::Trace), "invalid rule is skipped");
        assert!(options.validate().is_err());
        let overlap =
            LoggerFilterOptions { rules: vec![rule(None, Some("ab*ba"), LogLevel::Error)], ..Default::default() };
        assert_eq!(level(&overlap, "p", None, "aba"), Some(LogLevel::Error), ".NET matches overlapping prefix/suffix");
        assert_eq!(level(&overlap, "p", None, "abc"), Some(LogLevel::Trace));
        assert_eq!(level(&overlap, "p", None, "abba"), Some(LogLevel::Error));
    }

    #[test]
    fn filters_come_with_the_selected_rule() {
        let f: LogFilter = Arc::new(|_, _, l| l >= LogLevel::Error);
        let options = LoggerFilterOptions {
            rules: vec![LoggerFilterRule::new(None::<String>, Some("A"), None, Some(f))],
            ..Default::default()
        };
        let (min, filter) = select(&options, "p", None, "A.B");
        assert_eq!(min, None);
        assert!(filter.is_some());
        assert!(rule(Some("P"), Some("C"), LogLevel::Debug).to_string().contains("CategoryName: 'C'"));
    }
}
