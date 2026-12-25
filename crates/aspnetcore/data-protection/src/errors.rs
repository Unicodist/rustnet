//! `CryptographicException`s, with the messages of .NET.

use rustnet_system::{Exception, ExceptionKind, Guid};

const MORE: &str = "For more information go to https://aka.ms/aspnet/dataprotectionwarning";

pub(crate) fn cryptographic(message: impl Into<String>) -> Exception {
    Exception::of_kind(ExceptionKind::CryptographicException, message)
}

/// Says nothing about what is wrong, which would help an attacker.
pub(crate) fn invalid_payload() -> Exception {
    cryptographic(format!("The payload was invalid. {MORE}"))
}

pub(crate) fn not_protected() -> Exception {
    cryptographic(format!(
        "The provided payload cannot be decrypted because it was not protected with this protection provider. {MORE}"
    ))
}

pub(crate) fn newer_version() -> Exception {
    cryptographic(
        "The provided payload cannot be decrypted because it was protected with a newer version of the protection \
         provider.",
    )
}

pub(crate) fn key_not_found(id: &Guid) -> Exception {
    cryptographic(format!("The key {{{id}}} was not found in the key ring. {MORE}"))
}

pub(crate) fn key_revoked(id: &Guid) -> Exception {
    cryptographic(format!("The key {{{id}}} has been revoked. {MORE}"))
}

pub(crate) fn no_default_key() -> Exception {
    Exception::invalid_operation(format!(
        "The key ring does not contain a valid default protection key. The data protection system cannot create a new \
         key because auto-generation of keys is disabled. {MORE}"
    ))
}

pub(crate) fn protect_failed(inner: Exception) -> Exception {
    cryptographic(format!(
        "An error occurred while trying to encrypt the provided data. Refer to the inner exception for more \
         information. {MORE}"
    ))
    .with_inner(inner)
}

/// Every failure to unprotect is a `CryptographicException`.
pub(crate) fn unprotect_failed(inner: Exception) -> Exception {
    if inner.is(&ExceptionKind::CryptographicException) {
        return inner;
    }
    cryptographic(
        "An error occurred during a cryptographic operation. Refer to the inner exception for more information.",
    )
    .with_inner(inner)
}
