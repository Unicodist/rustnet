//! `ClaimsIdentity`

use crate::{Claim, ClaimTypes};
use std::borrow::Cow;

/// `ClaimsIdentity`: the claims that came from one way of signing in.
///
/// An identity is authenticated when it has an
/// [`authentication_type`](Self::authentication_type). `ClaimsIdentity::default()`
/// is the anonymous user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimsIdentity {
    claims: Vec<Claim>,
    authentication_type: Option<Cow<'static, str>>,
    name_claim_type: Cow<'static, str>,
    role_claim_type: Cow<'static, str>,
}

impl Default for ClaimsIdentity {
    fn default() -> Self {
        Self {
            claims: Vec::new(),
            authentication_type: None,
            name_claim_type: Cow::Borrowed(Self::DEFAULT_NAME_CLAIM_TYPE),
            role_claim_type: Cow::Borrowed(Self::DEFAULT_ROLE_CLAIM_TYPE),
        }
    }
}

impl ClaimsIdentity {
    /// `DefaultNameClaimType`
    pub const DEFAULT_NAME_CLAIM_TYPE: &'static str = ClaimTypes::NAME;
    /// `DefaultRoleClaimType`
    pub const DEFAULT_ROLE_CLAIM_TYPE: &'static str = ClaimTypes::ROLE;

    /// `new ClaimsIdentity(claims, authenticationType)`: an authenticated
    /// identity, unless `authentication_type` is empty.
    pub fn new(claims: impl IntoIterator<Item = Claim>, authentication_type: impl Into<Cow<'static, str>>) -> Self {
        Self {
            claims: claims.into_iter().collect(),
            authentication_type: Some(authentication_type.into()),
            ..Self::default()
        }
    }

    /// `new ClaimsIdentity(claims, authenticationType, nameType, roleType)`:
    /// also says which claims hold the user's name and roles.
    pub fn with_types(
        claims: impl IntoIterator<Item = Claim>,
        authentication_type: impl Into<Cow<'static, str>>,
        name_claim_type: impl Into<Cow<'static, str>>,
        role_claim_type: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self {
            name_claim_type: name_claim_type.into(),
            role_claim_type: role_claim_type.into(),
            ..Self::new(claims, authentication_type)
        }
    }

    /// `AuthenticationType`: how the user signed in.
    pub fn authentication_type(&self) -> Option<&str> {
        self.authentication_type.as_deref()
    }

    /// `IsAuthenticated`: whether there is an authentication type.
    pub fn is_authenticated(&self) -> bool {
        self.authentication_type().is_some_and(|kind| !kind.is_empty())
    }

    /// `NameClaimType`: the type of the claim that [`name`](Self::name) reads.
    pub fn name_claim_type(&self) -> &str {
        &self.name_claim_type
    }

    /// `RoleClaimType`: the type of the claims that hold roles.
    pub fn role_claim_type(&self) -> &str {
        &self.role_claim_type
    }

    /// `Name`
    pub fn name(&self) -> Option<&str> {
        self.find_first_value(&self.name_claim_type)
    }

    /// `Claims`
    pub fn claims(&self) -> impl Iterator<Item = &Claim> + '_ {
        self.claims.iter()
    }

    /// `AddClaim(claim)`
    pub fn add_claim(&mut self, claim: Claim) {
        self.claims.push(claim);
    }

    /// `AddClaims(claims)`
    pub fn add_claims(&mut self, claims: impl IntoIterator<Item = Claim>) {
        self.claims.extend(claims);
    }

    /// `RemoveClaim(claim)`: removes the first claim equal to `claim`.
    /// Whether there was one.
    pub fn remove_claim(&mut self, claim: &Claim) -> bool {
        let index = self.claims.iter().position(|existing| existing == claim);
        index.map(|index| self.claims.remove(index)).is_some()
    }

    /// `FindFirst(type)`. Claim types ignore case.
    pub fn find_first(&self, claim_type: &str) -> Option<&Claim> {
        self.claims.iter().find(|claim| claim.is_type(claim_type))
    }

    /// `FindFirst(type)?.Value`
    pub fn find_first_value(&self, claim_type: &str) -> Option<&str> {
        self.find_first(claim_type).map(Claim::value)
    }

    /// `FindAll(type)`
    pub fn find_all<'a>(&'a self, claim_type: &'a str) -> impl Iterator<Item = &'a Claim> + 'a {
        self.claims.iter().filter(move |claim| claim.is_type(claim_type))
    }

    /// `HasClaim(type, value)`. The type ignores case, the value doesn't.
    pub fn has_claim(&self, claim_type: &str, value: &str) -> bool {
        self.find_all(claim_type).any(|claim| claim.value() == value)
    }
}
