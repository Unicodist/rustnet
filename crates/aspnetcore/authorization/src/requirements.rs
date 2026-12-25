//! `Microsoft.AspNetCore.Authorization.Infrastructure`: the requirements that
//! [`AuthorizationPolicyBuilder`](crate::AuthorizationPolicyBuilder) adds.

use crate::{AuthorizationFuture, AuthorizationHandlerContext, IAuthorizationRequirement};
use rustnet_security_claims::ClaimsIdentity;
use std::fmt;

fn done<'a>(met: bool) -> AuthorizationFuture<'a, bool> {
    Box::pin(std::future::ready(Ok(met)))
}

/// `DenyAnonymousAuthorizationRequirement`: the user has signed in.
#[derive(Debug, Clone, Copy, Default)]
pub struct DenyAnonymousAuthorizationRequirement;

impl IAuthorizationRequirement for DenyAnonymousAuthorizationRequirement {
    fn check_async<'a>(&'a self, context: &'a AuthorizationHandlerContext) -> AuthorizationFuture<'a, bool> {
        done(context.user().is_authenticated())
    }

    fn describe(&self) -> String {
        "DenyAnonymousAuthorizationRequirement: Requires an authenticated user.".to_owned()
    }
}

/// `RolesAuthorizationRequirement`: the user has one of the roles.
#[derive(Debug, Clone)]
pub struct RolesAuthorizationRequirement {
    /// `AllowedRoles`
    pub allowed_roles: Vec<String>,
}

impl IAuthorizationRequirement for RolesAuthorizationRequirement {
    fn check_async<'a>(&'a self, context: &'a AuthorizationHandlerContext) -> AuthorizationFuture<'a, bool> {
        done(self.allowed_roles.iter().any(|role| context.user().is_in_role(role)))
    }

    fn describe(&self) -> String {
        format!(
            "RolesAuthorizationRequirement: User.IsInRole must be true for one of the following roles: ({})",
            self.allowed_roles.join("|")
        )
    }
}

/// `ClaimsAuthorizationRequirement`: the user has a claim of this type, with
/// one of the values if there are any.
#[derive(Debug, Clone)]
pub struct ClaimsAuthorizationRequirement {
    /// `ClaimType`
    pub claim_type: String,
    /// `AllowedValues`: empty allows any value.
    pub allowed_values: Vec<String>,
}

impl IAuthorizationRequirement for ClaimsAuthorizationRequirement {
    fn check_async<'a>(&'a self, context: &'a AuthorizationHandlerContext) -> AuthorizationFuture<'a, bool> {
        done(context.user().find_all(&self.claim_type).any(|claim| {
            self.allowed_values.is_empty() || self.allowed_values.iter().any(|value| value == claim.value())
        }))
    }

    fn describe(&self) -> String {
        let values = match self.allowed_values.as_slice() {
            [] => String::new(),
            values => format!(" and Claim.Value is one of the following values: ({})", values.join("|")),
        };
        format!("ClaimsAuthorizationRequirement: Claim.Type={}{values}", self.claim_type)
    }
}

/// `NameAuthorizationRequirement`: the user has this name.
#[derive(Debug, Clone)]
pub struct NameAuthorizationRequirement {
    /// `RequiredName`
    pub required_name: String,
}

impl IAuthorizationRequirement for NameAuthorizationRequirement {
    fn check_async<'a>(&'a self, context: &'a AuthorizationHandlerContext) -> AuthorizationFuture<'a, bool> {
        let mut names = context.user().identities().iter().filter_map(ClaimsIdentity::name);
        done(names.any(|name| name == self.required_name))
    }

    fn describe(&self) -> String {
        format!("NameAuthorizationRequirement: Requires a user identity with Name equal to {}", self.required_name)
    }
}

type Assertion = Box<dyn Fn(&AuthorizationHandlerContext) -> bool + Send + Sync>;

/// `AssertionRequirement`: a function decides.
pub struct AssertionRequirement {
    handler: Assertion,
}

impl AssertionRequirement {
    /// `new AssertionRequirement(handler)`
    pub fn new(handler: impl Fn(&AuthorizationHandlerContext) -> bool + Send + Sync + 'static) -> Self {
        Self { handler: Box::new(handler) }
    }
}

impl IAuthorizationRequirement for AssertionRequirement {
    fn check_async<'a>(&'a self, context: &'a AuthorizationHandlerContext) -> AuthorizationFuture<'a, bool> {
        done((self.handler)(context))
    }

    fn describe(&self) -> String {
        "AssertionRequirement: Handler assertion should evaluate to true.".to_owned()
    }
}

impl fmt::Debug for AssertionRequirement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AssertionRequirement")
    }
}

/// `OperationAuthorizationRequirement`: a named operation on a resource, such
/// as `Edit`, for a handler of yours to check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationAuthorizationRequirement {
    /// `Name`
    pub name: String,
}

impl IAuthorizationRequirement for OperationAuthorizationRequirement {
    fn describe(&self) -> String {
        format!("OperationAuthorizationRequirement: Name = {}", self.name)
    }
}
