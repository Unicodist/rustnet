//! `IDataProtectionProvider`, `IDataProtector` and their extensions.

use crate::errors::{cryptographic, unprotect_failed};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rustnet_system::{Exception, Result};
use std::sync::Arc;

/// `IDataProtectionProvider`: creates protectors. A service that
/// `add_data_protection` registers.
pub trait IDataProtectionProvider: Send + Sync {
    /// `CreateProtector(purpose)`: a protector for one use of the data. What
    /// it protects can only be unprotected with the same purpose, so data
    /// made for one use is no good for another. The purpose isn't a secret;
    /// the name of the component that uses it is a good one.
    ///
    /// A protector is a provider too: its protectors have both purposes.
    fn create_protector(&self, purpose: &str) -> Arc<dyn IDataProtector>;
}

/// `IDataProtector`: encrypts data, and notices if it was changed.
///
/// [`DataProtectorExtensions`] adds methods for text.
pub trait IDataProtector: IDataProtectionProvider {
    /// `Protect(plaintext)`
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>>;

    /// `Unprotect(protectedData)`: fails with a `CryptographicException` if
    /// the data was changed, protected for another purpose or by another
    /// application, or if its key was revoked.
    fn unprotect(&self, protected_data: &[u8]) -> Result<Vec<u8>>;

    /// `IPersistedDataProtector.DangerousUnprotect(protectedData,
    /// ignoreRevocationErrors)`: also reads data whose key was revoked, for
    /// data that is kept for long. Whoever caused the revocation may have
    /// written that data, so don't trust it.
    fn dangerous_unprotect(
        &self,
        protected_data: &[u8],
        ignore_revocation_errors: bool,
    ) -> Result<DangerousUnprotectResult> {
        let _ = ignore_revocation_errors;
        let plaintext = self.unprotect(protected_data)?;
        Ok(DangerousUnprotectResult { plaintext, requires_migration: false, was_revoked: false })
    }
}

/// What [`IDataProtector::dangerous_unprotect`] found.
#[derive(Clone, PartialEq, Eq)]
pub struct DangerousUnprotectResult {
    /// The data.
    pub plaintext: Vec<u8>,
    /// `requiresMigration`: a newer key is in use, so the data should be
    /// protected again.
    pub requires_migration: bool,
    /// `wasRevoked`: whether the key was revoked.
    pub was_revoked: bool,
}

impl std::fmt::Debug for DangerousUnprotectResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DangerousUnprotectResult")
            .field("requires_migration", &self.requires_migration)
            .field("was_revoked", &self.was_revoked)
            .finish_non_exhaustive()
    }
}

/// The part of `DataProtectionCommonExtensions` for providers.
pub trait DataProtectionProviderExtensions: IDataProtectionProvider {
    /// `CreateProtector(purposes)`: the same as calling
    /// [`create_protector`](IDataProtectionProvider::create_protector) for
    /// each. Fails without any.
    fn create_protector_for<'a>(&self, purposes: impl IntoIterator<Item = &'a str>) -> Result<Arc<dyn IDataProtector>> {
        let mut purposes = purposes.into_iter();
        let first = purposes.next().ok_or_else(|| {
            Exception::argument(
                "purposes",
                "The purposes collection cannot be null or empty and cannot contain null elements.",
            )
        })?;
        Ok(purposes.fold(self.create_protector(first), |protector, purpose| protector.create_protector(purpose)))
    }
}

impl<T: IDataProtectionProvider + ?Sized> DataProtectionProviderExtensions for T {}

/// The part of `DataProtectionCommonExtensions` for protectors: text.
pub trait DataProtectorExtensions: IDataProtector {
    /// `Protect(plaintext)`: protects text. The result is safe in URLs,
    /// headers and cookies.
    fn protect_string(&self, plaintext: &str) -> Result<String> {
        Ok(encode(&self.protect(plaintext.as_bytes())?))
    }

    /// `Unprotect(protectedData)`: the text that
    /// [`protect_string`](Self::protect_string) protected.
    fn unprotect_string(&self, protected_data: &str) -> Result<String> {
        into_text(self.unprotect(&decode(protected_data)?)?)
    }
}

impl<T: IDataProtector + ?Sized> DataProtectorExtensions for T {}

pub(crate) fn encode(data: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(data)
}

pub(crate) fn decode(text: &str) -> Result<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).map_err(|_| unprotect_failed(Exception::format("Malformed input: not Base64Url.")))
}

pub(crate) fn into_text(plaintext: Vec<u8>) -> Result<String> {
    // Without the bytes, which are secret.
    String::from_utf8(plaintext).map_err(|_| cryptographic("The payload isn't text."))
}
