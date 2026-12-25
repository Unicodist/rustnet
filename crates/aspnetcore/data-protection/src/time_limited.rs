//! `ITimeLimitedDataProtector`

use crate::errors::{cryptographic, invalid_payload};
use crate::provider::{decode, encode, into_text};
use crate::{DangerousUnprotectResult, IDataProtectionProvider, IDataProtector};
use rustnet_system::{DateTimeOffset, Result, TimeSpan};
use std::fmt;
use std::sync::Arc;

const PURPOSE: &str = "Microsoft.AspNetCore.DataProtection.TimeLimitedDataProtector.v1";

/// `ITimeLimitedDataProtector`: protects data for a limited time, such as the
/// token in a link that resets a password.
///
/// ```
/// use rustnet_aspnetcore_data_protection::*;
/// use rustnet_system::TimeSpan;
///
/// # fn main() -> rustnet_system::Result<()> {
/// let provider = EphemeralDataProtectionProvider::new()?;
/// let protector = provider.create_protector("Accounts.ResetPassword").to_time_limited_data_protector();
///
/// let token = protector.protect_string_for("ada", TimeSpan::from_hours(1.0)?)?;
/// assert_eq!(protector.unprotect_string(&token)?, "ada"); // fails an hour from now
/// # Ok(()) }
/// ```
///
/// Like every protector it stops working when its key is deleted or revoked,
/// so don't rely on it for data that is kept for years.
#[derive(Clone)]
pub struct TimeLimitedDataProtector {
    inner: Arc<dyn IDataProtector>,
    /// `inner` with a purpose of its own.
    timed: Arc<dyn IDataProtector>,
}

/// `DataProtectionAdvancedExtensions`
pub trait DataProtectionAdvancedExtensions {
    /// `ToTimeLimitedDataProtector()`
    fn to_time_limited_data_protector(&self) -> TimeLimitedDataProtector;
}

impl DataProtectionAdvancedExtensions for Arc<dyn IDataProtector> {
    fn to_time_limited_data_protector(&self) -> TimeLimitedDataProtector {
        TimeLimitedDataProtector { inner: self.clone(), timed: self.create_protector(PURPOSE) }
    }
}

impl TimeLimitedDataProtector {
    /// `CreateProtector(purpose)`
    pub fn create_protector(&self, purpose: &str) -> TimeLimitedDataProtector {
        self.inner.create_protector(purpose).to_time_limited_data_protector()
    }

    /// `Protect(plaintext, expiration)`
    pub fn protect_until(&self, plaintext: &[u8], expiration: DateTimeOffset) -> Result<Vec<u8>> {
        let mut data = Vec::with_capacity(8 + plaintext.len());
        data.extend(expiration.utc_ticks().to_be_bytes());
        data.extend(plaintext);
        self.timed.protect(&data)
    }

    /// `Protect(plaintext, lifetime)`
    pub fn protect_for(&self, plaintext: &[u8], lifetime: TimeSpan) -> Result<Vec<u8>> {
        self.protect_until(plaintext, DateTimeOffset::utc_now().add(lifetime)?)
    }

    /// `Unprotect(protectedData, out expiration)`: also when it expires.
    pub fn unprotect_with_expiration(&self, protected_data: &[u8]) -> Result<(Vec<u8>, DateTimeOffset)> {
        remove_expiration(self.timed.unprotect(protected_data)?)
    }

    /// [`dangerous_unprotect`](IDataProtector::dangerous_unprotect), and when
    /// the data expires. If it `requires_migration`, protect it again with
    /// [`protect_until`](Self::protect_until) that time.
    pub fn dangerous_unprotect_with_expiration(
        &self,
        protected_data: &[u8],
        ignore_revocation_errors: bool,
    ) -> Result<(DangerousUnprotectResult, DateTimeOffset)> {
        let result = self.timed.dangerous_unprotect(protected_data, ignore_revocation_errors)?;
        let (plaintext, expiration) = remove_expiration(result.plaintext)?;
        Ok((DangerousUnprotectResult { plaintext, ..result }, expiration))
    }

    /// `Protect(plaintext, expiration)` for text.
    pub fn protect_string_until(&self, plaintext: &str, expiration: DateTimeOffset) -> Result<String> {
        Ok(encode(&self.protect_until(plaintext.as_bytes(), expiration)?))
    }

    /// `Protect(plaintext, lifetime)` for text.
    pub fn protect_string_for(&self, plaintext: &str, lifetime: TimeSpan) -> Result<String> {
        Ok(encode(&self.protect_for(plaintext.as_bytes(), lifetime)?))
    }

    /// `Unprotect(protectedData, out expiration)` for text.
    pub fn unprotect_string_with_expiration(&self, protected_data: &str) -> Result<(String, DateTimeOffset)> {
        let (data, expiration) = self.unprotect_with_expiration(&decode(protected_data)?)?;
        Ok((into_text(data)?, expiration))
    }
}

/// The data after the time it starts with, unless that has passed.
fn remove_expiration(mut data: Vec<u8>) -> Result<(Vec<u8>, DateTimeOffset)> {
    let ticks = data.first_chunk().map(|ticks| i64::from_be_bytes(*ticks)).ok_or_else(invalid_payload)?;
    let expiration = DateTimeOffset::from_ticks(ticks, TimeSpan::ZERO).map_err(|_| invalid_payload())?;
    if expiration < DateTimeOffset::utc_now() {
        return Err(cryptographic(format!("The payload expired at {expiration}.")));
    }
    data.drain(..8);
    Ok((data, expiration))
}

impl IDataProtectionProvider for TimeLimitedDataProtector {
    fn create_protector(&self, purpose: &str) -> Arc<dyn IDataProtector> {
        Arc::new(self.create_protector(purpose))
    }
}

/// Without a time, protected data doesn't expire.
impl IDataProtector for TimeLimitedDataProtector {
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>> {
        self.protect_until(plaintext, DateTimeOffset::MAX_VALUE)
    }

    fn unprotect(&self, protected_data: &[u8]) -> Result<Vec<u8>> {
        Ok(self.unprotect_with_expiration(protected_data)?.0)
    }

    /// Never asks to migrate data that expires: `protect` would remove its
    /// time limit. See
    /// [`dangerous_unprotect_with_expiration`](TimeLimitedDataProtector::dangerous_unprotect_with_expiration).
    fn dangerous_unprotect(
        &self,
        protected_data: &[u8],
        ignore_revocation_errors: bool,
    ) -> Result<DangerousUnprotectResult> {
        let (result, expiration) =
            self.dangerous_unprotect_with_expiration(protected_data, ignore_revocation_errors)?;
        let requires_migration = result.requires_migration && expiration == DateTimeOffset::MAX_VALUE;
        Ok(DangerousUnprotectResult { requires_migration, ..result })
    }
}

impl fmt::Debug for TimeLimitedDataProtector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TimeLimitedDataProtector")
    }
}
