//! `JsonWebToken`

use crate::SecurityTokenError;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rustnet_security_claims::{Claim, ClaimValueTypes};
use rustnet_system::{DateTime, Exception, Result};
use serde_json::Value;
use std::fmt;

pub(crate) type Json = serde_json::Map<String, Value>;

pub(crate) fn decode_base64_url(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).ok()
}

/// `JsonWebToken`: the contents of a JWT. Reading a token says nothing about
/// whether it can be trusted:
/// [`validate_token`](crate::JsonWebTokenHandler::validate_token) does.
#[derive(Clone)]
pub struct JsonWebToken {
    encoded: String,
    header: Json,
    payload: Json,
    pub(crate) signature: Vec<u8>,
}

impl JsonWebToken {
    /// `new JsonWebToken(jwtEncodedString)`. Fails if it isn't a signed JWT.
    pub fn new(encoded: impl Into<String>) -> Result<Self> {
        let encoded = encoded.into();
        let malformed = |what: &str| {
            SecurityTokenError::Malformed.exception(format!("IDX12729: Unable to decode {what} of the token."))
        };
        let mut parts = encoded.split('.');
        let (Some(header), Some(payload), Some(signature)) = (parts.next(), parts.next(), parts.next()) else {
            return Err(SecurityTokenError::Malformed
                .exception("IDX12741: JWT must have three segments (JWS) separated by dots."));
        };
        match parts.count() {
            0 => {}
            2 => {
                return Err(SecurityTokenError::DecryptionFailed
                    .exception("IDX10609: Decryption failed. Encrypted tokens (JWE) are not supported."));
            }
            _ => {
                return Err(SecurityTokenError::Malformed
                    .exception("IDX12741: JWT must have three segments (JWS) separated by dots."));
            }
        }
        let object = |part: &str| -> Option<Json> { serde_json::from_slice(&decode_base64_url(part)?).ok() };
        let header = object(header).ok_or_else(|| malformed("the header"))?;
        let payload = object(payload).ok_or_else(|| malformed("the payload"))?;
        let signature = decode_base64_url(signature).ok_or_else(|| malformed("the signature"))?;
        Ok(Self { header, payload, signature, encoded })
    }

    /// `EncodedToken`
    pub fn encoded_token(&self) -> &str {
        &self.encoded
    }

    /// What the signature covers: everything before the last dot.
    pub(crate) fn signed_part(&self) -> &[u8] {
        self.encoded.rsplit_once('.').map_or("", |(signed, _)| signed).as_bytes()
    }

    /// The header.
    pub fn header(&self) -> &serde_json::Map<String, Value> {
        &self.header
    }

    /// The payload.
    pub fn payload(&self) -> &serde_json::Map<String, Value> {
        &self.payload
    }

    /// `Alg`: the signature's algorithm.
    pub fn alg(&self) -> Option<&str> {
        self.header.get("alg")?.as_str()
    }

    /// `Kid`: the id of the key that signed it.
    pub fn kid(&self) -> Option<&str> {
        self.header.get("kid")?.as_str()
    }

    /// `Typ`
    pub fn typ(&self) -> Option<&str> {
        self.header.get("typ")?.as_str()
    }

    /// `Issuer`: `iss`.
    pub fn issuer(&self) -> Option<&str> {
        self.payload.get("iss")?.as_str()
    }

    /// `Subject`: `sub`.
    pub fn subject(&self) -> Option<&str> {
        self.payload.get("sub")?.as_str()
    }

    /// `Id`: `jti`.
    pub fn id(&self) -> Option<&str> {
        self.payload.get("jti")?.as_str()
    }

    /// `Audiences`: `aud`, which is a string or an array of them.
    pub fn audiences(&self) -> impl Iterator<Item = &str> + '_ {
        let audiences = match self.payload.get("aud") {
            Some(Value::Array(items)) => items.as_slice(),
            Some(one) => std::slice::from_ref(one),
            None => &[],
        };
        audiences.iter().filter_map(Value::as_str)
    }

    /// `ValidTo`: `exp`, if it is there and a date.
    pub fn valid_to(&self) -> Option<DateTime> {
        self.time("exp").ok()?.map(date)
    }

    /// `ValidFrom`: `nbf`, if it is there and a date.
    pub fn valid_from(&self) -> Option<DateTime> {
        self.time("nbf").ok()?.map(date)
    }

    /// `IssuedAt`: `iat`, if it is there and a date.
    pub fn issued_at(&self) -> Option<DateTime> {
        self.time("iat").ok()?.map(date)
    }

    /// A date claim in seconds since 1970. Fails if it isn't a number, so
    /// that a malformed `exp` doesn't pass for a missing one.
    pub(crate) fn time(&self, name: &str) -> Result<Option<i64>> {
        let Some(value) = self.payload.get(name) else { return Ok(None) };
        // `as` saturates for numbers that don't fit.
        value.as_i64().or_else(|| value.as_f64().map(|seconds| seconds as i64)).map(Some).ok_or_else(|| {
            SecurityTokenError::Malformed.exception(format!("IDX14300: Could not parse '{name}' as a date."))
        })
    }

    /// `Claims`: the payload as claims. An array becomes one claim per item,
    /// an object stays JSON.
    pub fn claims(&self) -> Vec<Claim> {
        let issuer = self.issuer().unwrap_or(Claim::DEFAULT_ISSUER);
        let mut claims = Vec::with_capacity(self.payload.len());
        for (name, value) in &self.payload {
            let items = match value {
                Value::Array(items) => items.as_slice(),
                one => std::slice::from_ref(one),
            };
            claims.extend(items.iter().map(|item| to_claim(name, item).with_issuer(issuer.to_owned())));
        }
        claims
    }
}

/// Dates that `DateTime` can't hold become its first or last one.
pub(crate) fn date(seconds: i64) -> DateTime {
    DateTime::from_unix_time_seconds(seconds).unwrap_or(if seconds < 0 {
        DateTime::MIN_VALUE
    } else {
        DateTime::MAX_VALUE
    })
}

const JSON: &str = "JSON";
const JSON_NULL: &str = "JSON_NULL";

fn to_claim(name: &str, value: &Value) -> Claim {
    let (value, value_type) = match value {
        Value::String(text) => (text.clone(), ClaimValueTypes::STRING),
        Value::Bool(value) => (value.to_string(), ClaimValueTypes::BOOLEAN),
        Value::Number(number) => {
            let value_type = match number.as_i64() {
                Some(integer) if i32::try_from(integer).is_ok() => ClaimValueTypes::INTEGER,
                Some(_) => ClaimValueTypes::INTEGER64,
                None => ClaimValueTypes::DOUBLE,
            };
            (number.to_string(), value_type)
        }
        Value::Null => (String::new(), JSON_NULL),
        json => (json.to_string(), JSON),
    };
    Claim::new(name.to_owned(), value).with_value_type(value_type)
}

/// The JSON for a claim's value: a string, unless its type says otherwise.
pub(crate) fn from_claim(claim: &Claim) -> Value {
    let value = claim.value();
    let parsed = match claim.value_type() {
        ClaimValueTypes::BOOLEAN => value.to_ascii_lowercase().parse().ok().map(Value::Bool),
        ClaimValueTypes::INTEGER | ClaimValueTypes::INTEGER32 | ClaimValueTypes::INTEGER64 => {
            value.parse::<i64>().ok().map(Value::from)
        }
        ClaimValueTypes::DOUBLE => value.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Value::Number),
        JSON => serde_json::from_str(value).ok(),
        JSON_NULL => Some(Value::Null),
        _ => None,
    };
    parsed.unwrap_or_else(|| Value::from(value))
}

/// Without the signature: a whole token in a log could be used by whoever
/// reads it.
impl fmt::Debug for JsonWebToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JsonWebToken")
            .field("alg", &self.alg())
            .field("kid", &self.kid())
            .field("issuer", &self.issuer())
            .field("valid_to", &self.valid_to())
            .finish_non_exhaustive()
    }
}

/// `new JsonWebToken(text)`
impl std::str::FromStr for JsonWebToken {
    type Err = Exception;

    fn from_str(encoded: &str) -> Result<Self> {
        Self::new(encoded)
    }
}
