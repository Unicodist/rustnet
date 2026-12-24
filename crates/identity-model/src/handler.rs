//! `JsonWebTokenHandler`

use crate::algorithms::Algorithm;
use crate::keys::{Verification, too_short_for};
use crate::token::{Json, date, from_claim};
use crate::{JsonWebToken, SecurityTokenDescriptor, SecurityTokenError, TokenValidationParameters};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rustnet_security_claims::{Claim, ClaimTypes, ClaimsIdentity};
use rustnet_system::{DateTime, Exception, Result, TimeSpan};
use serde_json::Value;

/// `TokenValidationResult`: a token that passed validation.
#[derive(Debug, Clone)]
pub struct TokenValidationResult {
    /// `ClaimsIdentity`: the user the token is about.
    pub claims_identity: ClaimsIdentity,
    /// `SecurityToken`
    pub security_token: JsonWebToken,
}

/// `JsonWebTokenHandler`: creates and validates JSON Web Tokens. See the
/// [crate's example](crate).
#[derive(Debug, Clone)]
pub struct JsonWebTokenHandler {
    /// `MapInboundClaims`: whether [`validate_token`](Self::validate_token)
    /// gives the short names of common claims their
    /// [`ClaimTypes`]: `sub` becomes `NAME_IDENTIFIER`, `role` and `roles`
    /// become `ROLE`, `email` becomes `EMAIL`. False by default.
    pub map_inbound_claims: bool,
    /// `SetDefaultTimesOnTokenCreation`: whether a token without times gets
    /// `exp`, `nbf` and `iat`. True by default.
    pub set_default_times_on_token_creation: bool,
    /// `TokenLifetimeInMinutes`: 60 by default.
    pub token_lifetime_in_minutes: u32,
    /// `MaximumTokenSizeInBytes`: longer tokens are refused. 250 KB by default.
    pub maximum_token_size_in_bytes: usize,
}

impl Default for JsonWebTokenHandler {
    fn default() -> Self {
        Self {
            map_inbound_claims: false,
            set_default_times_on_token_creation: true,
            token_lifetime_in_minutes: 60,
            maximum_token_size_in_bytes: 250 * 1024,
        }
    }
}

/// `ClaimTypeMapping.InboundClaimTypeMap`, without ADFS's own claims.
fn inbound_claim_type(name: &str) -> Option<&'static str> {
    Some(match name {
        "actort" => ClaimTypes::ACTOR,
        "acr" => "http://schemas.microsoft.com/claims/authnclassreference",
        "amr" => "http://schemas.microsoft.com/claims/authnmethodsreferences",
        "birthdate" => ClaimTypes::DATE_OF_BIRTH,
        "email" => ClaimTypes::EMAIL,
        "family_name" => ClaimTypes::SURNAME,
        "gender" => ClaimTypes::GENDER,
        "given_name" => ClaimTypes::GIVEN_NAME,
        "idp" => "http://schemas.microsoft.com/identity/claims/identityprovider",
        "nameid" | "sub" => ClaimTypes::NAME_IDENTIFIER,
        "oid" => "http://schemas.microsoft.com/identity/claims/objectidentifier",
        "role" | "roles" => ClaimTypes::ROLE,
        "scp" => "http://schemas.microsoft.com/identity/claims/scope",
        "tid" => "http://schemas.microsoft.com/identity/claims/tenantid",
        "unique_name" => ClaimTypes::NAME,
        "upn" => ClaimTypes::UPN,
        "website" => ClaimTypes::WEBPAGE,
        _ => return None,
    })
}

impl JsonWebTokenHandler {
    /// `new JsonWebTokenHandler()`
    pub fn new() -> Self {
        Self::default()
    }

    /// `ReadJsonWebToken(token)`: the contents, **without checking them**.
    pub fn read_json_web_token(&self, token: &str) -> Result<JsonWebToken> {
        if token.len() > self.maximum_token_size_in_bytes {
            return Err(SecurityTokenError::Malformed.exception(format!(
                "IDX10209: Token has length: '{}' which is larger than the MaximumTokenSizeInBytes: '{}'.",
                token.len(),
                self.maximum_token_size_in_bytes
            )));
        }
        JsonWebToken::new(token)
    }

    /// `CreateToken(tokenDescriptor)`: a signed token.
    pub fn create_token(&self, descriptor: &SecurityTokenDescriptor) -> Result<String> {
        let credentials = descriptor.signing_credentials.as_ref().ok_or_else(|| {
            Exception::argument("tokenDescriptor", "SigningCredentials are required: tokens must be signed.")
        })?;
        let algorithm = Algorithm::parse(&credentials.algorithm).ok_or_else(|| {
            Exception::not_supported(format!(
                "IDX10634: Unable to create the SignatureProvider. Algorithm: '{}' is not supported.",
                credentials.algorithm
            ))
        })?;

        let mut header = Json::new();
        header.insert("alg".to_owned(), algorithm.name().into());
        header.insert("typ".to_owned(), descriptor.token_type.as_deref().unwrap_or("JWT").into());
        if let Some(key_id) = credentials.key.key_id() {
            header.insert("kid".to_owned(), key_id.into());
        }

        let mut payload = Json::new();
        for claim in descriptor.subject.iter().flat_map(ClaimsIdentity::claims) {
            let value = from_claim(claim);
            match payload.get_mut(claim.claim_type()) {
                None => drop(payload.insert(claim.claim_type().to_owned(), value)),
                Some(Value::Array(items)) => items.push(value),
                Some(first) => *first = Value::Array(vec![first.take(), value]),
            }
        }
        payload.extend(descriptor.claims.iter().map(|(name, value)| (name.clone(), value.clone())));
        if let Some(issuer) = &descriptor.issuer {
            payload.insert("iss".to_owned(), issuer.as_str().into());
        }
        let mut audiences: Vec<Value> =
            descriptor.audience.iter().chain(&descriptor.audiences).map(|audience| audience.as_str().into()).collect();
        match audiences.len() {
            0 => {}
            1 => drop(payload.insert("aud".to_owned(), audiences.remove(0))),
            _ => drop(payload.insert("aud".to_owned(), audiences.into())),
        }
        let now = DateTime::utc_now().to_unix_time_seconds();
        let expires = now + i64::from(self.token_lifetime_in_minutes) * 60;
        for (name, value, default) in [
            ("exp", descriptor.expires, expires),
            ("nbf", descriptor.not_before, now),
            ("iat", descriptor.issued_at, now),
        ] {
            if let Some(time) = value {
                payload.insert(name.to_owned(), time.to_universal_time().to_unix_time_seconds().into());
            } else if self.set_default_times_on_token_creation && !payload.contains_key(name) {
                payload.insert(name.to_owned(), default.into());
            }
        }
        if let (Some(expires), Some(not_before)) =
            (payload.get("exp").and_then(Value::as_i64), payload.get("nbf").and_then(Value::as_i64))
        {
            if expires <= not_before {
                return Err(Exception::argument(
                    "tokenDescriptor",
                    "IDX12401: Expires must be after NotBefore: set not_before for a token that has expired.",
                ));
            }
        }

        let mut token = String::new();
        for part in [header, payload] {
            URL_SAFE_NO_PAD.encode_string(Value::Object(part).to_string(), &mut token);
            token.push('.');
        }
        token.pop();
        let signature = credentials.key.sign(algorithm, token.as_bytes())?;
        token.push('.');
        URL_SAFE_NO_PAD.encode_string(signature, &mut token);
        Ok(token)
    }

    /// `ValidateTokenAsync(token, validationParameters)`: checks the
    /// signature, then the lifetime, audience, issuer and type. The error is
    /// a [`SecurityTokenError`].
    pub fn validate_token(&self, token: &str, parameters: &TokenValidationParameters) -> Result<TokenValidationResult> {
        self.validate_token_at(token, parameters, DateTime::utc_now().to_unix_time_seconds())
    }

    pub(crate) fn validate_token_at(
        &self,
        token: &str,
        parameters: &TokenValidationParameters,
        now: i64,
    ) -> Result<TokenValidationResult> {
        let token = self.read_json_web_token(token)?;
        validate_signature(&token, parameters)?;
        validate_lifetime(&token, parameters, now)?;
        validate_audience(&token, parameters)?;
        validate_issuer(&token, parameters)?;
        validate_type(&token, parameters)?;

        let mut claims = token.claims();
        if self.map_inbound_claims {
            for claim in &mut claims {
                if let Some(mapped) = inbound_claim_type(claim.claim_type()) {
                    *claim = Claim::new(mapped, claim.value())
                        .with_value_type(claim.value_type().to_owned())
                        .with_issuer(claim.issuer().to_owned());
                }
            }
        }
        let claims_identity = ClaimsIdentity::with_types(
            claims,
            parameters.authentication_type.clone(),
            parameters.name_claim_type.clone(),
            parameters.role_claim_type.clone(),
        );
        Ok(TokenValidationResult { claims_identity, security_token: token })
    }
}

fn validate_signature(token: &JsonWebToken, parameters: &TokenValidationParameters) -> Result<()> {
    let name = token.alg().unwrap_or_default();
    if name.is_empty() || name.eq_ignore_ascii_case("none") || token.signature.is_empty() {
        return Err(SecurityTokenError::InvalidSignature
            .exception("IDX10504: Unable to validate signature, token does not have a signature."));
    }
    if token.header().contains_key("crit") {
        return Err(SecurityTokenError::InvalidSignature
            .exception("The token has a 'crit' header, whose extensions are not supported."));
    }
    let algorithm = Algorithm::parse(name)
        .filter(|_| parameters.valid_algorithms.is_empty() || parameters.valid_algorithms.iter().any(|a| a == name))
        .ok_or_else(|| {
            SecurityTokenError::InvalidAlgorithm.exception(format!(
                "IDX10696: Algorithm validation failed. The token's algorithm '{}' is not valid.",
                name.escape_debug()
            ))
        })?;

    let kid = token.kid();
    let matches = |key: &&crate::SecurityKey| kid.is_some() && key.key_id() == kid;
    let issuer = token.issuer();
    let keys = parameters.keys().filter(|key| key.issuer().is_none_or(|own| issuer == Some(own)));
    let kid_matched = keys.clone().any(|key| matches(&key));
    let mut too_short = false;
    let mut tried = false;
    for key in keys.filter(|key| if kid_matched { matches(key) } else { parameters.try_all_issuer_signing_keys }) {
        match key.verify(algorithm, token.signed_part(), &token.signature) {
            Verification::Valid => return Ok(()),
            Verification::Invalid => tried = true,
            Verification::Unsupported => {}
            Verification::TooShort => too_short = true,
        }
    }
    if too_short {
        return Err(SecurityTokenError::InvalidSignature.exception(too_short_for(algorithm)));
    }
    let kid = kid.unwrap_or_default().escape_debug();
    Err(if kid_matched || (tried && token.kid().is_none()) {
        SecurityTokenError::InvalidSignature.exception(format!(
            "IDX10511: Signature validation failed. Token 'alg': '{}', 'kid': '{kid}'.",
            algorithm.name()
        ))
    } else {
        SecurityTokenError::SignatureKeyNotFound.exception(format!(
            "IDX10503: Signature validation failed. No signing key matches the token's 'kid': '{kid}' and 'alg': '{}'.",
            algorithm.name()
        ))
    })
}

fn time_text(seconds: i64) -> String {
    let date = date(seconds);
    date.to_string_format("MM/dd/yyyy HH:mm:ss").unwrap_or_else(|_| date.to_string())
}

fn validate_lifetime(token: &JsonWebToken, parameters: &TokenValidationParameters, now: i64) -> Result<()> {
    if !parameters.validate_lifetime {
        return Ok(());
    }
    let (not_before, expires) = (token.time("nbf")?, token.time("exp")?);
    let failed = |error: SecurityTokenError, message: String| {
        let mut exception = error.exception(message);
        for (name, time) in [("NotBefore", not_before), ("Expires", expires)] {
            if let Some(time) = time {
                exception = exception.with_data(name, time_text(time));
            }
        }
        Err(exception)
    };
    if expires.is_none() && parameters.require_expiration_time {
        return failed(
            SecurityTokenError::NoExpiration,
            "IDX10225: Lifetime validation failed. The token is missing an Expiration Time.".into(),
        );
    }
    if let (Some(not_before), Some(expires)) = (not_before, expires) {
        if not_before > expires {
            return failed(
                SecurityTokenError::InvalidLifetime,
                format!(
                    "IDX10224: Lifetime validation failed. The NotBefore (UTC): '{}' is after Expires (UTC): '{}'.",
                    time_text(not_before),
                    time_text(expires)
                ),
            );
        }
    }
    let skew = (parameters.clock_skew.ticks() / TimeSpan::TICKS_PER_SECOND).max(0);
    if let Some(not_before) = not_before.filter(|time| *time > now.saturating_add(skew)) {
        return failed(
            SecurityTokenError::NotYetValid,
            format!(
                "IDX10222: Lifetime validation failed. The token is not yet valid. ValidFrom (UTC): '{}', Current time \
                 (UTC): '{}'.",
                time_text(not_before),
                time_text(now)
            ),
        );
    }
    // RFC 7519: not accepted on or after `exp`.
    if let Some(expires) = expires.filter(|time| *time <= now.saturating_sub(skew)) {
        return failed(
            SecurityTokenError::Expired,
            format!(
                "IDX10223: Lifetime validation failed. The token is expired. ValidTo (UTC): '{}', Current time (UTC): \
                 '{}'.",
                time_text(expires),
                time_text(now)
            ),
        );
    }
    Ok(())
}

/// Empty values in the configuration never match anything.
fn candidates<'a>(one: &'a Option<String>, more: &'a [String]) -> impl Iterator<Item = &'a str> + Clone + 'a {
    one.iter().chain(more).map(String::as_str).filter(|value| !value.trim().is_empty())
}

fn validate_audience(token: &JsonWebToken, parameters: &TokenValidationParameters) -> Result<()> {
    if !parameters.validate_audience {
        return Ok(());
    }
    let mut valid = candidates(&parameters.valid_audience, &parameters.valid_audiences);
    let audiences = token.audiences().collect::<Vec<_>>().join(", ");
    let failed = |message: String| {
        Err(SecurityTokenError::InvalidAudience.exception(message).with_data("InvalidAudience", &*audiences))
    };
    if valid.clone().next().is_none() {
        return failed(
            "IDX10208: Unable to validate audience. TokenValidationParameters.ValidAudience and ValidAudiences are \
             empty."
                .into(),
        );
    }
    let trim = |audience: &str| {
        // The length that counts.
        let slash = parameters.ignore_trailing_slash_when_validating_audience && audience.ends_with('/');
        audience.len() - usize::from(slash)
    };
    let same = |a: &str, b: &str| a == b || (trim(a) > 0 && a[..trim(a)] == b[..trim(b)]);
    let is_valid = valid.any(|valid| token.audiences().any(|audience| same(valid, audience)));
    if is_valid {
        return Ok(());
    }
    failed(format!("IDX10214: Audience validation failed. Audiences: '{}'.", audiences.escape_debug()))
}

fn validate_issuer(token: &JsonWebToken, parameters: &TokenValidationParameters) -> Result<()> {
    if !parameters.validate_issuer {
        return Ok(());
    }
    let issuer = token.issuer().unwrap_or_default();
    let failed =
        |message: String| Err(SecurityTokenError::InvalidIssuer.exception(message).with_data("InvalidIssuer", issuer));
    let mut valid = candidates(&parameters.valid_issuer, &parameters.valid_issuers);
    if valid.clone().next().is_none() {
        return failed(
            "IDX10204: Unable to validate issuer. TokenValidationParameters.ValidIssuer and ValidIssuers are empty."
                .into(),
        );
    }
    if valid.any(|valid| valid == issuer) {
        return Ok(());
    }
    failed(format!("IDX10205: Issuer validation failed. Issuer: '{}'.", issuer.escape_debug()))
}

fn validate_type(token: &JsonWebToken, parameters: &TokenValidationParameters) -> Result<()> {
    if parameters.valid_types.is_empty() {
        return Ok(());
    }
    // Media types ignore case, and `application/` may be left out.
    let short = |name: &str| {
        let name = name.to_ascii_lowercase();
        name.strip_prefix("application/").map(str::to_owned).unwrap_or(name)
    };
    let typ = token.typ().unwrap_or_default();
    if !typ.is_empty() && parameters.valid_types.iter().any(|valid| short(valid) == short(typ)) {
        return Ok(());
    }
    Err(SecurityTokenError::InvalidType
        .exception(format!("IDX10257: Token type validation failed. Type: '{}'.", typ.escape_debug())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SecurityAlgorithms, SecurityTokenExceptionExt, SigningCredentials, SymmetricSecurityKey};

    const NOW: i64 = 1_800_000_000;

    fn check(times: &str, change: impl FnOnce(&mut TokenValidationParameters)) -> Option<SecurityTokenError> {
        let key = SymmetricSecurityKey::new([7; 32]);
        let handler = JsonWebTokenHandler { set_default_times_on_token_creation: false, ..Default::default() };
        let mut descriptor = SecurityTokenDescriptor {
            signing_credentials: Some(SigningCredentials::new(key.clone(), SecurityAlgorithms::HMAC_SHA256)),
            ..Default::default()
        };
        // Written by hand: create_token refuses impossible lifetimes.
        let payload: Json = serde_json::from_str(times).unwrap();
        descriptor.claims.insert("x".into(), 1.into());
        let token = handler.create_token(&descriptor).unwrap();
        let header = token.split('.').next().unwrap();
        let signed = format!("{header}.{}", URL_SAFE_NO_PAD.encode(Value::Object(payload).to_string()));
        let signature = crate::SecurityKey::from(key.clone()).sign(Algorithm::Hs256, signed.as_bytes()).unwrap();
        let token = format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature));
        let mut parameters = TokenValidationParameters {
            validate_issuer: false,
            validate_audience: false,
            issuer_signing_key: Some(key.into()),
            ..Default::default()
        };
        change(&mut parameters);
        handler.validate_token_at(&token, &parameters, NOW).err().map(|error| error.security_token_error().unwrap())
    }

    #[test]
    fn lifetime() {
        use SecurityTokenError::*;
        let exact = |parameters: &mut TokenValidationParameters| parameters.clock_skew = TimeSpan::ZERO;
        let default = |_: &mut TokenValidationParameters| {};
        assert_eq!(check(r#"{"exp":1800000001}"#, exact), None);
        assert_eq!(check(r#"{"exp":1800000000}"#, exact), Some(Expired));
        assert_eq!(check(r#"{"exp":1799999701}"#, default), None, "five minutes of skew");
        assert_eq!(check(r#"{"exp":1799999700}"#, default), Some(Expired));
        assert_eq!(check(r#"{"exp":1799999700.9}"#, default), Some(Expired));
        assert_eq!(check(r#"{"exp":1900000000,"nbf":1800000300}"#, default), None);
        assert_eq!(check(r#"{"exp":1900000000,"nbf":1800000301}"#, default), Some(NotYetValid));
        assert_eq!(check(r#"{"exp":1900000000,"nbf":1900000001}"#, default), Some(InvalidLifetime));
        assert_eq!(check("{}", default), Some(NoExpiration));
        assert_eq!(check(r#"{"exp":null}"#, default), Some(Malformed));
        assert_eq!(check(r#"{"exp":"1900000000"}"#, default), Some(Malformed));
        assert_eq!(check(r#"{"exp":-1e300}"#, default), Some(Expired));
        assert_eq!(check(r#"{"exp":1e300}"#, default), None);
        assert_eq!(check(r#"{"exp":1900000000,"nbf":"soon"}"#, default), Some(Malformed));
        assert_eq!(check("{}", |p| p.require_expiration_time = false), None);
        assert_eq!(check(r#"{"exp":1}"#, |p| p.validate_lifetime = false), None);
        let negative = |p: &mut TokenValidationParameters| p.clock_skew = TimeSpan::from_hms(0, -5, 0);
        assert_eq!(check(r#"{"exp":1800000001}"#, negative), None);
    }
}
