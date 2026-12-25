//! `KeyRingBasedDataProtector`

use crate::errors::{
    invalid_payload, key_not_found, key_revoked, newer_version, not_protected, protect_failed, unprotect_failed,
};
use crate::key_manager::braced;
use crate::key_ring::KeyRingProvider;
use crate::{DangerousUnprotectResult, IDataProtectionProvider, IDataProtector};
use rustnet_extensions_logging_abstractions::{ILogger, log_trace};
use rustnet_system::{Guid, Result};
use std::sync::Arc;

/// What every payload starts with. The last four bits are a version.
const MAGIC: [u8; 4] = [0x09, 0xF0, 0xC9, 0xF0];
const ID_LENGTH: usize = 16;
const HEADER_LENGTH: usize = MAGIC.len() + ID_LENGTH;

/// `KeyRingBasedDataProtector`. Without purposes it is the provider.
#[derive(Clone)]
pub(crate) struct KeyRingBasedDataProtector {
    keys: Arc<KeyRingProvider>,
    logger: Arc<dyn ILogger>,
    purposes: Vec<String>,
    /// The data that takes part in encryption: the header of a payload, and
    /// the purposes.
    additional_data: Vec<u8>,
}

impl KeyRingBasedDataProtector {
    pub fn new(keys: Arc<KeyRingProvider>, logger: Arc<dyn ILogger>) -> Self {
        Self { keys, logger, purposes: Vec::new(), additional_data: Vec::new() }
    }

    fn with_purpose(&self, purpose: &str) -> Self {
        let mut purposes = self.purposes.clone();
        purposes.push(purpose.to_owned());
        let mut additional_data = [MAGIC.as_slice(), &[0; ID_LENGTH]].concat();
        additional_data.extend((purposes.len() as u32).to_be_bytes());
        for purpose in &purposes {
            // With its length, as .NET's BinaryWriter writes text.
            let mut length = purpose.len();
            while length >= 0x80 {
                additional_data.push(length as u8 | 0x80);
                length >>= 7;
            }
            additional_data.push(length as u8);
            additional_data.extend(purpose.as_bytes());
        }
        Self { keys: self.keys.clone(), logger: self.logger.clone(), purposes, additional_data }
    }

    fn additional_data(&self, header: &[u8]) -> Vec<u8> {
        let mut data = self.additional_data.clone();
        data[..HEADER_LENGTH].copy_from_slice(header);
        data
    }

    /// The purposes as log messages show them.
    fn shown_purposes(&self) -> String {
        format!("('{}')", self.purposes.join("', '"))
    }

    fn try_unprotect(&self, data: &[u8], ignore_revocation: bool) -> Result<DangerousUnprotectResult> {
        let (header, payload) = data.split_at_checked(HEADER_LENGTH).ok_or_else(not_protected)?;
        let (magic, id) = header.split_at(MAGIC.len());
        if magic[..3] != MAGIC[..3] || magic[3] & 0xF0 != MAGIC[3] {
            return Err(not_protected());
        }
        if magic[3] != MAGIC[3] {
            return Err(newer_version());
        }
        let id = Guid::from_byte_array(id).map_err(|_| invalid_payload())?;
        log_trace!(
            self.logger,
            event_id = 5,
            "Performing unprotect operation to key {KeyId} with purposes {Purposes}.",
            braced(&id),
            self.shown_purposes()
        );
        let mut ring = self.keys.current()?;
        if ring.find(&id).is_none() {
            if let Some(newer) = self.keys.newer_than(&ring)? {
                ring = newer;
            }
        }
        let Some((encryptor, was_revoked)) = ring.find(&id) else {
            log_trace!(
                self.logger,
                event_id = 6,
                "Key {KeyId} was not found in the key ring. Unprotect operation cannot proceed.",
                braced(&id)
            );
            return Err(key_not_found(&id));
        };
        if was_revoked {
            if !ignore_revocation {
                log_trace!(
                    self.logger,
                    event_id = 8,
                    "Key {KeyId} was revoked. Unprotect operation cannot proceed.",
                    braced(&id)
                );
                return Err(key_revoked(&id));
            }
            log_trace!(
                self.logger,
                event_id = 7,
                "Key {KeyId} was revoked. Caller requested unprotect operation proceed regardless.",
                braced(&id)
            );
        }
        let plaintext = encryptor.decrypt(payload, &self.additional_data(header))?;
        let requires_migration = was_revoked || ring.default_key().is_ok_and(|(default, _)| id != default);
        Ok(DangerousUnprotectResult { plaintext, requires_migration, was_revoked })
    }
}

impl IDataProtectionProvider for KeyRingBasedDataProtector {
    fn create_protector(&self, purpose: &str) -> Arc<dyn IDataProtector> {
        Arc::new(self.with_purpose(purpose))
    }
}

impl IDataProtector for KeyRingBasedDataProtector {
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>> {
        let ring = self.keys.current().map_err(protect_failed)?;
        let (id, encryptor) = ring.default_key().map_err(protect_failed)?;
        log_trace!(
            self.logger,
            event_id = 31,
            "Performing protect operation to key {KeyId} with purposes {Purposes}.",
            braced(&id),
            self.shown_purposes()
        );
        let header = [MAGIC.as_slice(), &id.to_byte_array()].concat();
        encryptor.encrypt(plaintext, &self.additional_data(&header), &header).map_err(protect_failed)
    }

    fn unprotect(&self, protected_data: &[u8]) -> Result<Vec<u8>> {
        Ok(self.dangerous_unprotect(protected_data, false)?.plaintext)
    }

    fn dangerous_unprotect(
        &self,
        protected_data: &[u8],
        ignore_revocation_errors: bool,
    ) -> Result<DangerousUnprotectResult> {
        self.try_unprotect(protected_data, ignore_revocation_errors).map_err(unprotect_failed)
    }
}

/// The provider: it has no purpose yet, so it can't protect.
pub(crate) struct KeyRingBasedDataProtectionProvider {
    root: KeyRingBasedDataProtector,
}

impl KeyRingBasedDataProtectionProvider {
    /// With a first purpose that keeps applications apart.
    pub fn new(keys: Arc<KeyRingProvider>, logger: Arc<dyn ILogger>, application: Option<&str>) -> Self {
        let root = KeyRingBasedDataProtector::new(keys, logger);
        let root = match application.filter(|name| !name.is_empty()) {
            Some(application) => root.with_purpose(application),
            None => root,
        };
        Self { root }
    }
}

impl IDataProtectionProvider for KeyRingBasedDataProtectionProvider {
    fn create_protector(&self, purpose: &str) -> Arc<dyn IDataProtector> {
        self.root.create_protector(purpose)
    }
}
