//! `SecurityAlgorithms`

/// `SecurityAlgorithms`: the names of signature algorithms, as they appear in
/// a token's `alg` header.
#[derive(Debug, Clone, Copy)]
pub struct SecurityAlgorithms;

macro_rules! algorithms {
    ($($variant:ident $constant:ident $name:literal $dotnet:literal $about:literal;)*) => {
        impl SecurityAlgorithms {
            $(
                #[doc = concat!("`", $dotnet, "`: ", $about)]
                pub const $constant: &'static str = $name;
            )*
        }

        /// A supported algorithm. `none` isn't one.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum Algorithm {
            $($variant,)*
        }

        impl Algorithm {
            /// Names are case-sensitive (RFC 7515, section 4.1.1).
            pub fn parse(name: &str) -> Option<Self> {
                match name {
                    $($name => Some(Self::$variant),)*
                    _ => None,
                }
            }

            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)*
                }
            }
        }
    };
}

algorithms! {
    Hs256 HMAC_SHA256 "HS256" "HmacSha256" "HMAC with SHA-256 and a shared secret.";
    Hs384 HMAC_SHA384 "HS384" "HmacSha384" "HMAC with SHA-384 and a shared secret.";
    Hs512 HMAC_SHA512 "HS512" "HmacSha512" "HMAC with SHA-512 and a shared secret.";
    Rs256 RSA_SHA256 "RS256" "RsaSha256" "RSA PKCS#1 v1.5 with SHA-256.";
    Rs384 RSA_SHA384 "RS384" "RsaSha384" "RSA PKCS#1 v1.5 with SHA-384.";
    Rs512 RSA_SHA512 "RS512" "RsaSha512" "RSA PKCS#1 v1.5 with SHA-512.";
    Ps256 RSA_SSA_PSS_SHA256 "PS256" "RsaSsaPssSha256" "RSA PSS with SHA-256.";
    Ps384 RSA_SSA_PSS_SHA384 "PS384" "RsaSsaPssSha384" "RSA PSS with SHA-384.";
    Ps512 RSA_SSA_PSS_SHA512 "PS512" "RsaSsaPssSha512" "RSA PSS with SHA-512.";
    Es256 ECDSA_SHA256 "ES256" "EcdsaSha256" "ECDSA with the curve P-256 and SHA-256.";
    Es384 ECDSA_SHA384 "ES384" "EcdsaSha384" "ECDSA with the curve P-384 and SHA-384.";
    Es512 ECDSA_SHA512 "ES512" "EcdsaSha512" "ECDSA with the curve P-521 and SHA-512.";
}
