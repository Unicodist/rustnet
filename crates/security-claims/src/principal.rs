//! `ClaimsPrincipal`

use crate::{Claim, ClaimsIdentity};
use std::sync::Arc;

/// `ClaimsPrincipal`: a user, as one or more [`ClaimsIdentity`]s. Cheap to
/// clone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaimsPrincipal {
    identities: Arc<Vec<ClaimsIdentity>>,
}

impl ClaimsPrincipal {
    /// `new ClaimsPrincipal(identity)`
    pub fn new(identity: ClaimsIdentity) -> Self {
        Self::from_identities([identity])
    }

    /// `new ClaimsPrincipal(identities)`
    pub fn from_identities(identities: impl IntoIterator<Item = ClaimsIdentity>) -> Self {
        Self { identities: Arc::new(identities.into_iter().collect()) }
    }

    /// `Identities`
    pub fn identities(&self) -> &[ClaimsIdentity] {
        &self.identities
    }

    /// `Identity`: the first identity.
    pub fn identity(&self) -> Option<&ClaimsIdentity> {
        self.identities.first()
    }

    /// `AddIdentity(identity)`
    pub fn add_identity(&mut self, identity: ClaimsIdentity) {
        Arc::make_mut(&mut self.identities).push(identity);
    }

    /// `AddIdentities(identities)`
    pub fn add_identities(&mut self, identities: impl IntoIterator<Item = ClaimsIdentity>) {
        Arc::make_mut(&mut self.identities).extend(identities);
    }

    /// `Identities.Any(identity => identity.IsAuthenticated)`: whether the
    /// user has signed in, in any way.
    pub fn is_authenticated(&self) -> bool {
        self.identities.iter().any(ClaimsIdentity::is_authenticated)
    }

    /// `Identity?.Name`: the name in the first identity.
    pub fn name(&self) -> Option<&str> {
        self.identity()?.name()
    }

    /// `Claims`: the claims of every identity.
    pub fn claims(&self) -> impl Iterator<Item = &Claim> + '_ {
        self.identities.iter().flat_map(ClaimsIdentity::claims)
    }

    /// `FindFirst(type)`. Claim types ignore case.
    pub fn find_first(&self, claim_type: &str) -> Option<&Claim> {
        self.identities.iter().find_map(|identity| identity.find_first(claim_type))
    }

    /// `FindFirstValue(type)`
    pub fn find_first_value(&self, claim_type: &str) -> Option<&str> {
        self.find_first(claim_type).map(Claim::value)
    }

    /// `FindAll(type)`
    pub fn find_all<'a>(&'a self, claim_type: &'a str) -> impl Iterator<Item = &'a Claim> + 'a {
        self.identities.iter().flat_map(move |identity| identity.find_all(claim_type))
    }

    /// `HasClaim(type, value)`. The type ignores case, the value doesn't.
    pub fn has_claim(&self, claim_type: &str, value: &str) -> bool {
        self.identities.iter().any(|identity| identity.has_claim(claim_type, value))
    }

    /// `IsInRole(role)`: whether an identity has `role` among its claims of
    /// its own [`role_claim_type`](ClaimsIdentity::role_claim_type). Case
    /// matters.
    pub fn is_in_role(&self, role: &str) -> bool {
        self.identities.iter().any(|identity| identity.has_claim(identity.role_claim_type(), role))
    }
}

impl From<ClaimsIdentity> for ClaimsPrincipal {
    fn from(identity: ClaimsIdentity) -> Self {
        Self::new(identity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClaimTypes, ClaimValueTypes};

    #[test]
    fn anonymous() {
        for user in [
            ClaimsPrincipal::default(),
            ClaimsPrincipal::new(ClaimsIdentity::default()),
            ClaimsPrincipal::new(ClaimsIdentity::new([Claim::new(ClaimTypes::NAME, "x")], "")),
        ] {
            assert!(!user.is_authenticated());
        }
        assert_eq!(ClaimsPrincipal::default().name(), None);
    }

    #[test]
    fn roles_use_each_identitys_claim_type() {
        let own =
            ClaimsIdentity::with_types([Claim::new("role", "admin"), Claim::new("name", "Ada")], "jwt", "name", "role");
        let default = ClaimsIdentity::new([Claim::new("role", "owner"), Claim::new(ClaimTypes::ROLE, "user")], "key");
        let user = ClaimsPrincipal::from_identities([own, default]);
        assert!(user.is_in_role("admin") && user.is_in_role("user"));
        assert!(!user.is_in_role("owner"), "not a role claim of its identity");
        assert!(!user.is_in_role("Admin"), "case matters");
        assert_eq!(user.name(), Some("Ada"));
    }

    #[test]
    fn claims_across_identities() {
        let mut user = ClaimsPrincipal::new(ClaimsIdentity::new([Claim::new("scope", "read")], "a"));
        let before = user.clone();
        user.add_identity(ClaimsIdentity::new([Claim::new("Scope", "write").with_issuer("me")], "b"));
        assert_eq!(user.find_all("SCOPE").map(Claim::value).collect::<Vec<_>>(), ["read", "write"]);
        assert!(user.has_claim("scope", "write") && !user.has_claim("scope", "WRITE"));
        assert_eq!(before.claims().count(), 1, "a clone is independent");
        let claim = user.find_first("scope").unwrap();
        assert_eq!((claim.issuer(), claim.value_type()), (Claim::DEFAULT_ISSUER, ClaimValueTypes::STRING));
    }

    #[test]
    fn changing_an_identity() {
        let mut identity = ClaimsIdentity::default();
        identity.add_claims([Claim::new("a", "1"), Claim::new("a", "1")]);
        assert!(identity.remove_claim(&Claim::new("a", "1")));
        assert_eq!(identity.claims().count(), 1);
        assert!(!identity.remove_claim(&Claim::new("a", "2")));
    }
}
