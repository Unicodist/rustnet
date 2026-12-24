//! `Claim`

use crate::ClaimValueTypes;
use std::borrow::Cow;
use std::fmt;

/// `Claim`: one statement about a user, such as their name or a role,
/// together with who made it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Claim {
    claim_type: Cow<'static, str>,
    value: String,
    value_type: Cow<'static, str>,
    issuer: Cow<'static, str>,
}

impl Claim {
    /// `ClaimsIdentity.DefaultIssuer`: the issuer of claims that don't name one.
    pub const DEFAULT_ISSUER: &'static str = "LOCAL AUTHORITY";

    /// `new Claim(type, value)`: a string, issued by
    /// [`DEFAULT_ISSUER`](Self::DEFAULT_ISSUER).
    pub fn new(claim_type: impl Into<Cow<'static, str>>, value: impl Into<String>) -> Self {
        Self {
            claim_type: claim_type.into(),
            value: value.into(),
            value_type: Cow::Borrowed(ClaimValueTypes::STRING),
            issuer: Cow::Borrowed(Self::DEFAULT_ISSUER),
        }
    }

    /// The claim with another [`value_type`](Self::value_type).
    pub fn with_value_type(mut self, value_type: impl Into<Cow<'static, str>>) -> Self {
        self.value_type = value_type.into();
        self
    }

    /// The claim with another [`issuer`](Self::issuer).
    pub fn with_issuer(mut self, issuer: impl Into<Cow<'static, str>>) -> Self {
        self.issuer = issuer.into();
        self
    }

    /// `Type`: what the claim says, often one of [`ClaimTypes`](crate::ClaimTypes).
    pub fn claim_type(&self) -> &str {
        &self.claim_type
    }

    /// `Value`
    pub fn value(&self) -> &str {
        &self.value
    }

    /// `ValueType`: how to read the value, one of [`ClaimValueTypes`].
    pub fn value_type(&self) -> &str {
        &self.value_type
    }

    /// `Issuer`: who made the claim.
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    /// Claim types ignore case.
    pub(crate) fn is_type(&self, claim_type: &str) -> bool {
        self.claim_type.eq_ignore_ascii_case(claim_type)
    }
}

/// `type: value`
impl fmt::Display for Claim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.claim_type, self.value)
    }
}

impl fmt::Debug for Claim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Claim({self})")
    }
}
