//! `AuthenticationProperties`

use rustnet_system::DateTimeOffset;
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
    tokens: Vec<(String, String)>,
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

    /// `GetTokens()`: the names and values.
    pub fn get_tokens(&self) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.tokens.iter().map(|(name, value)| (name.as_str(), value.as_str()))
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
            .field("tokens", &self.tokens.iter().map(|(name, _)| name).collect::<Vec<_>>())
            .finish()
    }
}
