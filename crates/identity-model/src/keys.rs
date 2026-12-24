//! `SecurityKey` and its kinds.

use crate::algorithms::Algorithm;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{self, EcdsaKeyPair, KeyPair, ParsedPublicKey, RsaKeyPair, VerificationAlgorithm};
use aws_lc_rs::{hmac, rsa};
use rustnet_system::{Exception, Result};
use std::fmt;
use std::sync::{Arc, OnceLock};

/// `SecurityKey`: a key that signs tokens or checks their signatures. Cheap
/// to clone.
///
/// Make one from a [`SymmetricSecurityKey`], [`RsaSecurityKey`],
/// [`ECDsaSecurityKey`] or [`JsonWebKey`](crate::JsonWebKey) with `into()`.
#[derive(Clone)]
pub struct SecurityKey {
    material: Arc<Material>,
    key_id: Option<Arc<str>>,
    /// The only algorithm the key is for, from a JWK's `alg`.
    only: Option<Algorithm>,
    /// The only issuer whose tokens the key may check.
    issuer: Option<Arc<str>>,
}

// Always behind an `Arc`, so the size doesn't matter.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Material {
    Symmetric(Vec<u8>),
    Rsa(Rsa),
    Ec(Ec),
}

pub(crate) struct Rsa {
    /// The public key in DER, and parsed for each algorithm once it is used.
    public: Vec<u8>,
    parsed: [OnceLock<Option<ParsedPublicKey>>; 6],
    pair: Option<RsaKeyPair>,
}

pub(crate) struct Ec {
    algorithm: Algorithm,
    public: ParsedPublicKey,
    pair: Option<EcdsaKeyPair>,
}

/// What checking a signature with one key came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verification {
    Valid,
    Invalid,
    /// The key isn't for this algorithm.
    Unsupported,
    /// The secret is shorter than the algorithm needs.
    TooShort,
}

/// The algorithm, minimum secret length in bytes (RFC 7518, section 3.2).
fn hmac_algorithm(algorithm: Algorithm) -> Option<(hmac::Algorithm, usize)> {
    match algorithm {
        Algorithm::Hs256 => Some((hmac::HMAC_SHA256, 32)),
        Algorithm::Hs384 => Some((hmac::HMAC_SHA384, 48)),
        Algorithm::Hs512 => Some((hmac::HMAC_SHA512, 64)),
        _ => None,
    }
}

/// The verification algorithm, how to sign with it, and its place in
/// [`Rsa::parsed`].
fn rsa_algorithm(
    algorithm: Algorithm,
) -> Option<(&'static dyn VerificationAlgorithm, &'static dyn signature::RsaEncoding, usize)> {
    Some(match algorithm {
        Algorithm::Rs256 => (&signature::RSA_PKCS1_2048_8192_SHA256, &signature::RSA_PKCS1_SHA256, 0),
        Algorithm::Rs384 => (&signature::RSA_PKCS1_2048_8192_SHA384, &signature::RSA_PKCS1_SHA384, 1),
        Algorithm::Rs512 => (&signature::RSA_PKCS1_2048_8192_SHA512, &signature::RSA_PKCS1_SHA512, 2),
        Algorithm::Ps256 => (&signature::RSA_PSS_2048_8192_SHA256, &signature::RSA_PSS_SHA256, 3),
        Algorithm::Ps384 => (&signature::RSA_PSS_2048_8192_SHA384, &signature::RSA_PSS_SHA384, 4),
        Algorithm::Ps512 => (&signature::RSA_PSS_2048_8192_SHA512, &signature::RSA_PSS_SHA512, 5),
        _ => return None,
    })
}

type EcCurve = (Algorithm, &'static dyn VerificationAlgorithm, &'static signature::EcdsaSigningAlgorithm);

/// A curve has one algorithm in JWT.
fn curves() -> [EcCurve; 3] {
    [
        (Algorithm::Es256, &signature::ECDSA_P256_SHA256_FIXED, &signature::ECDSA_P256_SHA256_FIXED_SIGNING),
        (Algorithm::Es384, &signature::ECDSA_P384_SHA384_FIXED, &signature::ECDSA_P384_SHA384_FIXED_SIGNING),
        (Algorithm::Es512, &signature::ECDSA_P521_SHA512_FIXED, &signature::ECDSA_P521_SHA512_FIXED_SIGNING),
    ]
}

fn invalid_key(message: impl Into<String>) -> Exception {
    Exception::argument("key", message)
}

impl Rsa {
    /// `public` is a DER `RSAPublicKey` or `SubjectPublicKeyInfo`.
    fn new(public: &[u8], pair: Option<RsaKeyPair>) -> Result<Self> {
        let public = rsa::PublicKey::from_der(public).map_err(|_| invalid_key("The RSA public key is not valid."))?;
        let bits = public.modulus_len() * 8;
        if !(2048..=8192).contains(&bits) {
            return Err(invalid_key(format!("An RSA key needs 2048 to 8192 bits; this one has {bits}.")));
        }
        Ok(Self { public: public.as_ref().to_vec(), parsed: Default::default(), pair })
    }
}

impl Ec {
    pub fn from_point(algorithm: Algorithm, public: &[u8]) -> Result<Self> {
        curves()
            .into_iter()
            .filter(|(curve, ..)| *curve == algorithm)
            .find_map(|(_, verification, _)| ParsedPublicKey::new(verification, public).ok())
            .map(|public| Self { algorithm, public, pair: None })
            .ok_or_else(|| invalid_key("The elliptic curve public key is not valid."))
    }
}

impl SecurityKey {
    pub(crate) fn new(material: Material) -> Self {
        Self { material: Arc::new(material), key_id: None, only: None, issuer: None }
    }

    pub(crate) fn rsa_from_components(modulus: &[u8], exponent: &[u8]) -> Result<Self> {
        use aws_lc_rs::encoding::{AsDer, PublicKeyX509Der};
        let components = rsa::PublicKeyComponents { n: modulus, e: exponent };
        let der: PublicKeyX509Der<'_> =
            components.as_der().map_err(|_| invalid_key("The RSA public key is not valid."))?;
        Ok(Self::new(Material::Rsa(Rsa::new(der.as_ref(), None)?)))
    }

    pub(crate) fn only_for(mut self, algorithm: Algorithm) -> Self {
        self.only = Some(algorithm);
        self
    }

    /// `KeyId`: tells keys apart; tokens name it in their `kid` header.
    pub fn key_id(&self) -> Option<&str> {
        self.key_id.as_deref()
    }

    /// `KeyId = keyId`: the key with another id.
    pub fn with_key_id(mut self, key_id: impl Into<String>) -> Self {
        self.key_id = Some(key_id.into().into());
        self
    }

    /// The key, but only for tokens whose `iss` is `issuer`. With several
    /// issuers, this keeps the key of one from signing tokens in the name of
    /// another.
    pub fn with_issuer(mut self, issuer: impl Into<String>) -> Self {
        self.issuer = Some(issuer.into().into());
        self
    }

    /// The issuer set by [`with_issuer`](Self::with_issuer).
    pub fn issuer(&self) -> Option<&str> {
        self.issuer.as_deref()
    }

    pub(crate) fn verify(&self, algorithm: Algorithm, message: &[u8], tag: &[u8]) -> Verification {
        // The key decides which algorithms are possible, never the token
        // alone: a public key must not be taken for an HMAC secret.
        if self.only.is_some_and(|only| only != algorithm) {
            return Verification::Unsupported;
        }
        let valid = match &*self.material {
            Material::Symmetric(secret) => {
                let Some((algorithm, minimum)) = hmac_algorithm(algorithm) else { return Verification::Unsupported };
                if secret.len() < minimum {
                    return Verification::TooShort;
                }
                hmac::verify(&hmac::Key::new(algorithm, secret), message, tag).is_ok()
            }
            Material::Rsa(key) => {
                let Some((algorithm, _, index)) = rsa_algorithm(algorithm) else { return Verification::Unsupported };
                let parsed = key.parsed[index].get_or_init(|| ParsedPublicKey::new(algorithm, &key.public).ok());
                parsed.as_ref().is_some_and(|public| public.verify_sig(message, tag).is_ok())
            }
            Material::Ec(key) if key.algorithm == algorithm => key.public.verify_sig(message, tag).is_ok(),
            Material::Ec(_) => return Verification::Unsupported,
        };
        if valid { Verification::Valid } else { Verification::Invalid }
    }

    pub(crate) fn sign(&self, algorithm: Algorithm, message: &[u8]) -> Result<Vec<u8>> {
        let unsupported = || {
            Exception::not_supported(format!(
                "IDX10634: Unable to create the SignatureProvider. Algorithm: '{}', SecurityKey: '{self:?}' is not \
                 supported.",
                algorithm.name()
            ))
        };
        let no_private_key = || {
            Exception::invalid_operation(format!(
                "IDX10638: Cannot create the SignatureProvider, the key '{self:?}' has no private key."
            ))
        };
        let failed = |_| Exception::new("Signing the token failed.");
        if self.only.is_some_and(|only| only != algorithm) {
            return Err(unsupported());
        }
        match &*self.material {
            Material::Symmetric(secret) => {
                let (hmac_algorithm, minimum) = hmac_algorithm(algorithm).ok_or_else(unsupported)?;
                if secret.len() < minimum {
                    return Err(Exception::argument_out_of_range("keyBytes", too_short(algorithm, minimum)));
                }
                Ok(hmac::sign(&hmac::Key::new(hmac_algorithm, secret), message).as_ref().to_vec())
            }
            Material::Rsa(key) => {
                let (_, encoding, _) = rsa_algorithm(algorithm).ok_or_else(unsupported)?;
                let pair = key.pair.as_ref().ok_or_else(no_private_key)?;
                let mut signature = vec![0; pair.public_modulus_len()];
                pair.sign(encoding, &SystemRandom::new(), message, &mut signature).map_err(failed)?;
                Ok(signature)
            }
            Material::Ec(key) => {
                if key.algorithm != algorithm {
                    return Err(unsupported());
                }
                let pair = key.pair.as_ref().ok_or_else(no_private_key)?;
                Ok(pair.sign(&SystemRandom::new(), message).map_err(failed)?.as_ref().to_vec())
            }
        }
    }
}

pub(crate) fn too_short(algorithm: Algorithm, minimum: usize) -> String {
    format!(
        "IDX10720: Unable to create KeyedHashAlgorithm for algorithm '{}', the key size must be at least '{}' bits.",
        algorithm.name(),
        minimum * 8
    )
}

/// [`too_short`] for a key that [`SecurityKey::verify`] found too short.
pub(crate) fn too_short_for(algorithm: Algorithm) -> String {
    too_short(algorithm, hmac_algorithm(algorithm).map_or(0, |(_, minimum)| minimum))
}

/// Never shows the key itself.
impl fmt::Debug for SecurityKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match &*self.material {
            Material::Symmetric(_) => "SymmetricSecurityKey",
            Material::Rsa(_) => "RsaSecurityKey",
            Material::Ec(_) => "ECDsaSecurityKey",
        };
        write!(f, "{kind}, KeyId: '{}'", self.key_id().unwrap_or_default())
    }
}

macro_rules! key_kind {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone)]
        pub struct $name(pub(crate) SecurityKey);

        impl $name {
            /// `KeyId`: tells keys apart; tokens name it in their `kid` header.
            pub fn key_id(&self) -> Option<&str> {
                self.0.key_id()
            }

            /// `KeyId = keyId`: the key with another id.
            pub fn with_key_id(self, key_id: impl Into<String>) -> Self {
                Self(self.0.with_key_id(key_id))
            }
        }

        impl From<$name> for SecurityKey {
            fn from(key: $name) -> Self {
                key.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}
pub(crate) use key_kind;

key_kind! {
    /// `SymmetricSecurityKey`: a secret that both signs and checks, for the
    /// `HS*` algorithms. It needs at least as many bytes as the hash: 32
    /// random ones for `HS256`.
    SymmetricSecurityKey
}

impl SymmetricSecurityKey {
    /// `new SymmetricSecurityKey(key)`
    pub fn new(key: impl AsRef<[u8]>) -> Self {
        Self(SecurityKey::new(Material::Symmetric(key.as_ref().to_vec())))
    }
}

key_kind! {
    /// `RsaSecurityKey`: an RSA key of at least 2048 bits, for the `RS*` and
    /// `PS*` algorithms.
    RsaSecurityKey
}

impl RsaSecurityKey {
    /// A key in PEM, as with `RSA.ImportFromPem`: `PUBLIC KEY` or
    /// `RSA PUBLIC KEY` to check signatures, `PRIVATE KEY` or
    /// `RSA PRIVATE KEY` to make them too.
    pub fn from_pem(pem: impl AsRef<[u8]>) -> Result<Self> {
        let (kind, der) = read_pem(pem.as_ref())?;
        let pair = match kind.as_str() {
            "PUBLIC KEY" | "RSA PUBLIC KEY" => {
                return Ok(Self(SecurityKey::new(Material::Rsa(Rsa::new(&der, None)?))));
            }
            "PRIVATE KEY" => RsaKeyPair::from_pkcs8(&der),
            "RSA PRIVATE KEY" => RsaKeyPair::from_der(&der),
            _ => return Err(invalid_key("The PEM text is not an RSA key.")),
        };
        let pair = pair.map_err(|error| invalid_key(format!("The RSA private key is not valid: {error}.")))?;
        let public = pair.public_key().as_ref().to_vec();
        Ok(Self(SecurityKey::new(Material::Rsa(Rsa::new(&public, Some(pair))?))))
    }
}

key_kind! {
    /// `ECDsaSecurityKey`: an elliptic curve key, for the algorithm of its
    /// curve: `ES256` (P-256), `ES384` (P-384) or `ES512` (P-521).
    ECDsaSecurityKey
}

impl ECDsaSecurityKey {
    /// A key in PEM, as with `ECDsa.ImportFromPem`: `PUBLIC KEY` to check
    /// signatures, `PRIVATE KEY` or `EC PRIVATE KEY` to make them too.
    pub fn from_pem(pem: impl AsRef<[u8]>) -> Result<Self> {
        let (kind, der) = read_pem(pem.as_ref())?;
        let key = match kind.as_str() {
            "PUBLIC KEY" => curves().into_iter().find_map(|(curve, ..)| Ec::from_point(curve, &der).ok()),
            "PRIVATE KEY" | "EC PRIVATE KEY" => curves().into_iter().find_map(|(curve, _, signing)| {
                let pair = match kind.as_str() {
                    "PRIVATE KEY" => EcdsaKeyPair::from_pkcs8(signing, &der),
                    _ => EcdsaKeyPair::from_private_key_der(signing, &der),
                }
                .ok()?;
                let public = Ec::from_point(curve, pair.public_key().as_ref()).ok()?;
                Some(Ec { pair: Some(pair), ..public })
            }),
            _ => None,
        };
        let key = key.ok_or_else(|| invalid_key("The PEM text is not a P-256, P-384 or P-521 key."))?;
        Ok(Self(SecurityKey::new(Material::Ec(key))))
    }
}

/// The first key in `pem`, with its label. Skips sections such as
/// `EC PARAMETERS`.
fn read_pem(pem: &[u8]) -> Result<(String, Vec<u8>)> {
    const LABELS: [&str; 5] = ["PUBLIC KEY", "RSA PUBLIC KEY", "PRIVATE KEY", "RSA PRIVATE KEY", "EC PRIVATE KEY"];
    let sections = pem::parse_many(pem).unwrap_or_default();
    let key = sections.into_iter().find(|section| LABELS.contains(&section.tag()));
    key.map(|section| (section.tag().to_owned(), section.into_contents()))
        .ok_or_else(|| invalid_key("No supported key formats were found. Check that the input is a key in PEM."))
}
