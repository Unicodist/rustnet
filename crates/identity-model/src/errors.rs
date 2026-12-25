//! `SecurityTokenException` and its subclasses.

use rustnet_system::{Exception, ExceptionKind};

macro_rules! errors {
    ($($(#[$doc:meta])* $name:ident $class:literal;)*) => {
        /// Why a token was refused: the subclasses of `SecurityTokenException`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum SecurityTokenError {
            $($(#[$doc])* $name,)*
        }

        impl SecurityTokenError {
            /// The .NET exception's full name.
            pub fn type_name(self) -> &'static str {
                match self {
                    $(Self::$name => concat!("Microsoft.IdentityModel.Tokens.", $class),)*
                }
            }

            fn from_type_name(name: &str) -> Option<Self> {
                match name.strip_prefix("Microsoft.IdentityModel.Tokens.")? {
                    $($class => Some(Self::$name),)*
                    _ => None,
                }
            }
        }
    };
}

errors! {
    /// `SecurityTokenMalformedException`: not a JWT.
    Malformed "SecurityTokenMalformedException";
    /// `SecurityTokenDecryptionFailedException`: encrypted, which isn't supported.
    DecryptionFailed "SecurityTokenDecryptionFailedException";
    /// `SecurityTokenInvalidAlgorithmException`: signed in a way that isn't allowed.
    InvalidAlgorithm "SecurityTokenInvalidAlgorithmException";
    /// `SecurityTokenSignatureKeyNotFoundException`: no key for the signature.
    SignatureKeyNotFound "SecurityTokenSignatureKeyNotFoundException";
    /// `SecurityTokenInvalidSignatureException`
    InvalidSignature "SecurityTokenInvalidSignatureException";
    /// `SecurityTokenNoExpirationException`
    NoExpiration "SecurityTokenNoExpirationException";
    /// `SecurityTokenInvalidLifetimeException`: it expires before it is valid.
    InvalidLifetime "SecurityTokenInvalidLifetimeException";
    /// `SecurityTokenNotYetValidException`
    NotYetValid "SecurityTokenNotYetValidException";
    /// `SecurityTokenExpiredException`
    Expired "SecurityTokenExpiredException";
    /// `SecurityTokenInvalidAudienceException`: meant for another service.
    InvalidAudience "SecurityTokenInvalidAudienceException";
    /// `SecurityTokenInvalidIssuerException`: from an issuer that isn't trusted.
    InvalidIssuer "SecurityTokenInvalidIssuerException";
    /// `SecurityTokenInvalidTypeException`: another kind of token.
    InvalidType "SecurityTokenInvalidTypeException";
}

impl SecurityTokenError {
    pub(crate) fn exception(self, message: impl Into<String>) -> Exception {
        Exception::custom(self.type_name(), message)
    }
}

/// Recognizes a `SecurityTokenException`.
///
/// Its [`data`](Exception::data) has the properties of the .NET class:
/// `Expires` and `NotBefore`, `InvalidAudience` or `InvalidIssuer`.
pub trait SecurityTokenExceptionExt {
    /// Why the token was refused, or `None` for any other exception.
    fn security_token_error(&self) -> Option<SecurityTokenError>;
}

impl SecurityTokenExceptionExt for Exception {
    fn security_token_error(&self) -> Option<SecurityTokenError> {
        match self.kind() {
            ExceptionKind::Custom(name) => SecurityTokenError::from_type_name(name),
            _ => None,
        }
    }
}
