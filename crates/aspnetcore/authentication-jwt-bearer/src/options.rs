//! `JwtBearerOptions` and `JwtBearerDefaults`

use crate::{JwtBearerEvents, TokenValidationParameters};
use rustnet_aspnetcore_authentication::{__inherit_scheme_options, AuthenticationSchemeOptions};

/// `JwtBearerDefaults`
#[derive(Debug)]
pub struct JwtBearerDefaults;

impl JwtBearerDefaults {
    /// `JwtBearerDefaults.AuthenticationScheme`
    pub const AUTHENTICATION_SCHEME: &'static str = "Bearer";
}

/// `JwtBearerOptions`: how a scheme checks tokens. Also has the options of
/// [`AuthenticationSchemeOptions`], such as `forward_challenge`.
#[derive(Debug, Clone)]
pub struct JwtBearerOptions {
    /// `TokenValidationParameters`: what tokens must satisfy. Needs at least
    /// a signing key, an issuer and an audience.
    pub token_validation_parameters: TokenValidationParameters,
    /// `Audience`: who tokens must be for, unless
    /// `token_validation_parameters` says so.
    pub audience: Option<String>,
    /// `Challenge`: what the `WWW-Authenticate` header starts with, `Bearer`
    /// by default.
    pub challenge: String,
    /// `IncludeErrorDetails`: whether that header says why a token was
    /// refused. True by default.
    pub include_error_details: bool,
    /// `SaveToken`: whether `context.get_token_async("access_token")` returns
    /// the token. True by default.
    pub save_token: bool,
    /// `MapInboundClaims`: whether claims get the long names of
    /// [`ClaimTypes`](rustnet_security_claims::ClaimTypes), so that a `role`
    /// claim is a role and `sub` is the `NAME_IDENTIFIER`. True by default. If you turn it off, set
    /// `role_claim_type` and `name_claim_type` of the validation parameters.
    pub map_inbound_claims: bool,
    /// `Events`: functions of yours to call while a request is
    /// authenticated.
    pub events: JwtBearerEvents,
    /// The options of the base class.
    pub base: AuthenticationSchemeOptions,
}

__inherit_scheme_options!(JwtBearerOptions);

impl Default for JwtBearerOptions {
    fn default() -> Self {
        Self {
            token_validation_parameters: TokenValidationParameters::default(),
            audience: None,
            challenge: JwtBearerDefaults::AUTHENTICATION_SCHEME.to_owned(),
            include_error_details: true,
            save_token: true,
            map_inbound_claims: true,
            events: JwtBearerEvents::default(),
            base: AuthenticationSchemeOptions::default(),
        }
    }
}
