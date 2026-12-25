//! `JsonWebKey` and `JsonWebKeySet`

use crate::SecurityKey;
use crate::algorithms::Algorithm;
use crate::keys::{Ec, Material, key_kind};
use crate::token::{Json, decode_base64_url};
use rustnet_system::{Exception, Result};
use std::fmt;

key_kind! {
    /// `JsonWebKey`: a public key or a shared secret in JSON (RFC 7517), the
    /// form in which identity providers publish their keys.
    JsonWebKey
}

fn invalid(message: impl fmt::Display) -> Exception {
    Exception::argument("json", format!("IDX10805: Error deserializing json into a JsonWebKey: {message}."))
}

impl JsonWebKey {
    /// `new JsonWebKey(json)`: an `RSA`, `EC` or `oct` key for signatures.
    /// The private part of an `RSA` or `EC` key is ignored.
    pub fn new(json: &str) -> Result<Self> {
        Self::from_json(&serde_json::from_str(json).map_err(invalid)?)
    }

    fn from_json(json: &Json) -> Result<Self> {
        let text = |name: &str| json.get(name).and_then(serde_json::Value::as_str);
        let bytes = |name: &str| {
            text(name)
                .and_then(decode_base64_url)
                .ok_or_else(|| invalid(format_args!("'{name}' is missing or invalid")))
        };
        if text("use").is_some_and(|usage| usage != "sig") {
            return Err(invalid("the key is not for signatures"));
        }
        if let Some(operations) = json.get("key_ops").and_then(serde_json::Value::as_array) {
            if !operations.iter().any(|operation| operation == "verify" || operation == "sign") {
                return Err(invalid("the key is not for signatures"));
            }
        }
        let mut key = match text("kty") {
            Some("RSA") => SecurityKey::rsa_from_components(&bytes("n")?, &bytes("e")?)?,
            Some("oct") => SecurityKey::new(Material::Symmetric(bytes("k")?)),
            Some("EC") => {
                let (algorithm, size) = match text("crv") {
                    Some("P-256") => (Algorithm::Es256, 32),
                    Some("P-384") => (Algorithm::Es384, 48),
                    Some("P-521") => (Algorithm::Es512, 66),
                    _ => return Err(invalid("the curve is not supported")),
                };
                let (x, y) = (bytes("x")?, bytes("y")?);
                if x.len() != size || y.len() != size {
                    return Err(invalid("the coordinates don't fit the curve"));
                }
                // An uncompressed point.
                SecurityKey::new(Material::Ec(Ec::from_point(algorithm, &[&[4], &x[..], &y[..]].concat())?))
            }
            _ => return Err(invalid("the key type is not supported")),
        };
        if let Some(algorithm) = text("alg") {
            let algorithm = Algorithm::parse(algorithm).ok_or_else(|| invalid("the algorithm is not supported"))?;
            key = key.only_for(algorithm);
        }
        if let Some(key_id) = text("kid") {
            key = key.with_key_id(key_id);
        }
        Ok(Self(key))
    }
}

/// `JsonWebKeySet`: the document at an identity provider's `jwks_uri`.
#[derive(Debug, Clone, Default)]
pub struct JsonWebKeySet {
    keys: Vec<SecurityKey>,
}

impl JsonWebKeySet {
    /// `new JsonWebKeySet(json)`. Keys that can't check signatures, or are
    /// of a kind that isn't supported, are left out.
    pub fn new(json: &str) -> Result<Self> {
        let set: Json = serde_json::from_str(json).map_err(invalid)?;
        let keys = set.get("keys").and_then(serde_json::Value::as_array).ok_or_else(|| invalid("'keys' is missing"))?;
        let keys = keys.iter().filter_map(serde_json::Value::as_object);
        Ok(Self { keys: keys.filter_map(|key| JsonWebKey::from_json(key).ok()).map(Into::into).collect() })
    }

    /// `GetSigningKeys()`
    pub fn get_signing_keys(&self) -> &[SecurityKey] {
        &self.keys
    }
}
