//! `TokenValidationParameters`, `SecurityTokenDescriptor` and
//! `SigningCredentials`

use crate::SecurityKey;
use rustnet_security_claims::ClaimsIdentity;
use rustnet_system::{DateTime, TimeSpan};

/// `TokenValidationParameters`: what a token must satisfy.
///
/// By default its signature, issuer, audience and lifetime are all checked,
/// so set at least a signing key, an issuer and an audience: without them
/// every token is refused.
#[derive(Debug, Clone)]
pub struct TokenValidationParameters {
    /// `ValidIssuer`
    pub valid_issuer: Option<String>,
    /// `ValidIssuers`, in addition to `valid_issuer`.
    pub valid_issuers: Vec<String>,
    /// `ValidateIssuer`: whether the token's `iss` must be a valid issuer.
    pub validate_issuer: bool,
    /// `ValidAudience`
    pub valid_audience: Option<String>,
    /// `ValidAudiences`, in addition to `valid_audience`.
    pub valid_audiences: Vec<String>,
    /// `ValidateAudience`: whether the token's `aud` must contain a valid
    /// audience.
    pub validate_audience: bool,
    /// `IgnoreTrailingSlashWhenValidatingAudience`: true by default.
    pub ignore_trailing_slash_when_validating_audience: bool,
    /// `ValidateLifetime`: whether now must be between `nbf` and `exp`.
    pub validate_lifetime: bool,
    /// `RequireExpirationTime`: whether a token without `exp` is refused
    /// when the lifetime is validated.
    pub require_expiration_time: bool,
    /// `ClockSkew`: how much clocks may differ, five minutes by default. A
    /// token is accepted this long after it expires. Negative is zero.
    pub clock_skew: TimeSpan,
    /// `IssuerSigningKey`
    pub issuer_signing_key: Option<SecurityKey>,
    /// `IssuerSigningKeys`, in addition to `issuer_signing_key`.
    pub issuer_signing_keys: Vec<SecurityKey>,
    /// `TryAllIssuerSigningKeys`: whether to try every key when none has the
    /// id the token names. True by default.
    pub try_all_issuer_signing_keys: bool,
    /// `ValidAlgorithms`: the algorithms to accept, from
    /// [`SecurityAlgorithms`](crate::SecurityAlgorithms). Empty accepts all
    /// those the signing keys are for.
    pub valid_algorithms: Vec<String>,
    /// `ValidTypes`: the `typ` headers to accept, such as `at+jwt`. Empty
    /// accepts any.
    pub valid_types: Vec<String>,
    /// `NameClaimType`: the claim that holds the user's name.
    pub name_claim_type: String,
    /// `RoleClaimType`: the claims that hold the user's roles.
    pub role_claim_type: String,
    /// `AuthenticationType` of the identity that is created.
    pub authentication_type: String,
}

impl Default for TokenValidationParameters {
    fn default() -> Self {
        Self {
            valid_issuer: None,
            valid_issuers: Vec::new(),
            validate_issuer: true,
            valid_audience: None,
            valid_audiences: Vec::new(),
            validate_audience: true,
            ignore_trailing_slash_when_validating_audience: true,
            validate_lifetime: true,
            require_expiration_time: true,
            clock_skew: TimeSpan::from_hms(0, 5, 0),
            issuer_signing_key: None,
            issuer_signing_keys: Vec::new(),
            try_all_issuer_signing_keys: true,
            valid_algorithms: Vec::new(),
            valid_types: Vec::new(),
            name_claim_type: ClaimsIdentity::DEFAULT_NAME_CLAIM_TYPE.to_owned(),
            role_claim_type: ClaimsIdentity::DEFAULT_ROLE_CLAIM_TYPE.to_owned(),
            authentication_type: "AuthenticationTypes.Federation".to_owned(),
        }
    }
}

impl TokenValidationParameters {
    pub(crate) fn keys(&self) -> impl Iterator<Item = &SecurityKey> + Clone + '_ {
        self.issuer_signing_key.iter().chain(&self.issuer_signing_keys)
    }
}

/// `SigningCredentials`: a key, and the algorithm to sign with.
#[derive(Debug, Clone)]
pub struct SigningCredentials {
    /// `Key`
    pub key: SecurityKey,
    /// `Algorithm`: one of [`SecurityAlgorithms`](crate::SecurityAlgorithms).
    pub algorithm: String,
}

impl SigningCredentials {
    /// `new SigningCredentials(key, algorithm)`
    pub fn new(key: impl Into<SecurityKey>, algorithm: impl Into<String>) -> Self {
        Self { key: key.into(), algorithm: algorithm.into() }
    }
}

/// `SecurityTokenDescriptor`: what goes into a new token.
#[derive(Debug, Clone, Default)]
pub struct SecurityTokenDescriptor {
    /// `Issuer`: `iss`.
    pub issuer: Option<String>,
    /// `Audience`: `aud`.
    pub audience: Option<String>,
    /// `Audiences`, in addition to `audience`.
    pub audiences: Vec<String>,
    /// `Subject`: the claims about the user. Several claims of one type
    /// become an array.
    pub subject: Option<ClaimsIdentity>,
    /// `Claims`: any other JSON, which replaces claims of the same name in
    /// `subject`.
    pub claims: serde_json::Map<String, serde_json::Value>,
    /// `Expires`: `exp`. An hour after the token is created by default.
    pub expires: Option<DateTime>,
    /// `NotBefore`: `nbf`. Now by default.
    pub not_before: Option<DateTime>,
    /// `IssuedAt`: `iat`. Now by default.
    pub issued_at: Option<DateTime>,
    /// `TokenType`: the `typ` header, `JWT` by default.
    pub token_type: Option<String>,
    /// `SigningCredentials`: required.
    pub signing_credentials: Option<SigningCredentials>,
}
