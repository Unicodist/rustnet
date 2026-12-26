//! `AuthenticationProperties`

use rustnet_system::globalization::DateTimeStyles;
use rustnet_system::{DateTimeOffset, Result};
use std::collections::BTreeMap;
use std::fmt;

/// `AuthenticationProperties`: what a scheme remembers about an
/// authentication, or is told about a challenge.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct AuthenticationProperties {
    /// `Items`: values of the scheme's own.
    pub items: BTreeMap<String, String>,
    /// `RedirectUri`: where to go after signing in, for schemes that
    /// redirect.
    pub redirect_uri: Option<String>,
    /// `IssuedUtc`
    pub issued_utc: Option<DateTimeOffset>,
    /// `ExpiresUtc`
    pub expires_utc: Option<DateTimeOffset>,
    /// `IsPersistent`: whether the user stays signed in when the browser
    /// closes ("remember me").
    pub is_persistent: bool,
    /// `AllowRefresh`: whether the time in
    /// [`expires_utc`](Self::expires_utc) may move on while the user is
    /// active. `None` leaves it to the scheme.
    pub allow_refresh: Option<bool>,
    // Public for `..Default::default()`.
    #[doc(hidden)]
    pub tokens: Vec<(String, String)>,
}

impl AuthenticationProperties {
    /// `new AuthenticationProperties()`
    pub fn new() -> Self {
        Self::default()
    }

    /// `StoreTokens(tokens)`: replaces the tokens, given as names and values.
    pub fn store_tokens<N: Into<String>, V: Into<String>>(&mut self, tokens: impl IntoIterator<Item = (N, V)>) {
        self.tokens = tokens.into_iter().map(|(name, value)| (name.into(), value.into())).collect();
    }

    /// `GetTokenValue(tokenName)`
    pub fn get_token_value(&self, name: &str) -> Option<&str> {
        self.tokens.iter().find(|(token, _)| token == name).map(|(_, value)| value.as_str())
    }

    /// `UpdateTokenValue(tokenName, tokenValue)`: whether there is a token of
    /// this name, whose value it now is.
    pub fn update_token_value(&mut self, name: &str, value: impl Into<String>) -> bool {
        let token = self.tokens.iter_mut().find(|(token, _)| token == name);
        token.map(|(_, old)| *old = value.into()).is_some()
    }

    /// `GetTokens()`: the names and values.
    pub fn get_tokens(&self) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.tokens.iter().map(|(name, value)| (name.as_str(), value.as_str()))
    }
}

const ISSUED: &str = ".issued";
const EXPIRES: &str = ".expires";
const PERSISTENT: &str = ".persistent";
const REDIRECT: &str = ".redirect";
const REFRESH: &str = ".refresh";
const TOKEN_NAMES: &str = ".TokenNames";
const TOKEN: &str = ".Token.";
/// `r`: whole seconds.
const DATE: &str = "r";

/// .NET keeps everything in `Items`, and this is how it is stored.
impl AuthenticationProperties {
    pub(crate) fn to_items(&self) -> Result<BTreeMap<String, String>> {
        let mut items = self.items.clone();
        let mut set = |name: &str, value: Option<String>| {
            if let Some(value) = value {
                items.insert(name.to_owned(), value);
            }
        };
        let date = |date: Option<DateTimeOffset>| date.map(|date| date.to_string_format(DATE)).transpose();
        set(ISSUED, date(self.issued_utc)?);
        set(EXPIRES, date(self.expires_utc)?);
        set(PERSISTENT, self.is_persistent.then(String::new));
        set(REDIRECT, self.redirect_uri.clone());
        set(REFRESH, self.allow_refresh.map(|allow| if allow { "True" } else { "False" }.to_owned()));
        if !self.tokens.is_empty() {
            let names: Vec<&str> = self.tokens.iter().map(|(name, _)| name.as_str()).collect();
            set(TOKEN_NAMES, Some(names.join(";")));
            for (name, value) in &self.tokens {
                set(&format!("{TOKEN}{name}"), Some(value.clone()));
            }
        }
        Ok(items)
    }

    pub(crate) fn from_items(mut items: BTreeMap<String, String>) -> Self {
        let mut date = |name: &str| {
            let date = DateTimeOffset::try_parse_exact(items.get(name)?, DATE, DateTimeStyles::NONE).ok()??;
            items.remove(name);
            Some(date)
        };
        let (issued_utc, expires_utc) = (date(ISSUED), date(EXPIRES));
        let is_persistent = items.remove(PERSISTENT).is_some();
        let redirect_uri = items.remove(REDIRECT);
        let allow_refresh = items.remove(REFRESH).and_then(|allow| allow.trim().to_ascii_lowercase().parse().ok());
        let mut tokens = Vec::new();
        for name in items.remove(TOKEN_NAMES).unwrap_or_default().split(';') {
            if let Some(value) = items.remove(&format!("{TOKEN}{name}")) {
                tokens.push((name.to_owned(), value));
            }
        }
        Self { items, redirect_uri, issued_utc, expires_utc, is_persistent, allow_refresh, tokens }
    }
}

/// Shows names only: the values are credentials.
impl fmt::Debug for AuthenticationProperties {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthenticationProperties")
            .field("items", &self.items.keys())
            .field("redirect_uri", &self.redirect_uri)
            .field("issued_utc", &self.issued_utc)
            .field("expires_utc", &self.expires_utc)
            .field("is_persistent", &self.is_persistent)
            .field("allow_refresh", &self.allow_refresh)
            .field("tokens", &self.tokens.iter().map(|(name, _)| name).collect::<Vec<_>>())
            .finish()
    }
}
