//! Authenticated encryption with one key, in the format of ASP.NET Core.
//!
//! A payload is `key modifier | IV | ciphertext | tag`. The random key
//! modifier takes part in deriving a key for that payload alone from the
//! master key, with the KDF of NIST SP 800-108 in counter mode over
//! HMAC-SHA512.

use crate::errors::{cryptographic, invalid_payload};
use aws_lc_rs::cipher::{
    AES_128, AES_192, AES_256, DecryptionContext, EncryptionContext, PaddedBlockDecryptingKey,
    PaddedBlockEncryptingKey, UnboundCipherKey,
};
use aws_lc_rs::error::Unspecified;
use aws_lc_rs::iv::FixedLength;
use aws_lc_rs::{aead, cipher, hmac, rand};
use rustnet_system::{Exception, Result};
use std::fmt;

/// `EncryptionAlgorithm`: how payloads are encrypted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum EncryptionAlgorithm {
    /// `AES_128_CBC`
    Aes128Cbc,
    /// `AES_192_CBC`
    Aes192Cbc,
    /// `AES_256_CBC`: the default.
    #[default]
    Aes256Cbc,
    /// `AES_128_GCM`
    Aes128Gcm,
    /// `AES_192_GCM`
    Aes192Gcm,
    /// `AES_256_GCM`
    Aes256Gcm,
}

/// `ValidationAlgorithm`: how changes to a payload are noticed. AES-GCM does
/// that by itself and doesn't use it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ValidationAlgorithm {
    /// `HMACSHA256`: the default.
    #[default]
    HmacSha256,
    /// `HMACSHA512`
    HmacSha512,
}

impl EncryptionAlgorithm {
    const ALL: [Self; 6] =
        [Self::Aes128Cbc, Self::Aes192Cbc, Self::Aes256Cbc, Self::Aes128Gcm, Self::Aes192Gcm, Self::Aes256Gcm];

    /// Its name in .NET, which stored keys have.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Aes128Cbc => "AES_128_CBC",
            Self::Aes192Cbc => "AES_192_CBC",
            Self::Aes256Cbc => "AES_256_CBC",
            Self::Aes128Gcm => "AES_128_GCM",
            Self::Aes192Gcm => "AES_192_GCM",
            Self::Aes256Gcm => "AES_256_GCM",
        }
    }

    pub(crate) fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|algorithm| algorithm.name() == name)
    }

    pub(crate) fn is_gcm(self) -> bool {
        matches!(self, Self::Aes128Gcm | Self::Aes192Gcm | Self::Aes256Gcm)
    }

    fn key_length(self) -> usize {
        match self {
            Self::Aes128Cbc | Self::Aes128Gcm => 16,
            Self::Aes192Cbc | Self::Aes192Gcm => 24,
            Self::Aes256Cbc | Self::Aes256Gcm => 32,
        }
    }
}

impl ValidationAlgorithm {
    /// Its name in .NET, which stored keys have.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::HmacSha256 => "HMACSHA256",
            Self::HmacSha512 => "HMACSHA512",
        }
    }

    pub(crate) fn parse(name: &str) -> Option<Self> {
        [Self::HmacSha256, Self::HmacSha512].into_iter().find(|algorithm| algorithm.name() == name)
    }

    fn hmac(self) -> hmac::Algorithm {
        match self {
            Self::HmacSha256 => hmac::HMAC_SHA256,
            Self::HmacSha512 => hmac::HMAC_SHA512,
        }
    }

    /// The length of its key, and of its tag.
    fn length(self) -> usize {
        match self {
            Self::HmacSha256 => 32,
            Self::HmacSha512 => 64,
        }
    }
}

/// `AuthenticatedEncryptorConfiguration`: the algorithms of new keys.
/// AES-256-CBC with HMAC-SHA256 by default, as in .NET. Existing keys keep
/// theirs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AuthenticatedEncryptorConfiguration {
    /// `EncryptionAlgorithm`
    pub encryption_algorithm: EncryptionAlgorithm,
    /// `ValidationAlgorithm`
    pub validation_algorithm: ValidationAlgorithm,
}

/// The length of a new master key.
pub(crate) const MASTER_KEY_LENGTH: usize = 64;
/// A shorter master key can't be right.
const MIN_MASTER_KEY_LENGTH: usize = 32;
const KEY_MODIFIER_LENGTH: usize = 16;
const BLOCK_LENGTH: usize = 16;
/// The length of the longest derived keys: AES-256 and HMAC-SHA512.
const MAX_DERIVED_LENGTH: usize = 32 + 64;

pub(crate) struct Encryptor {
    configuration: AuthenticatedEncryptorConfiguration,
    master_key: hmac::Key,
    /// Names the algorithms, so that keys derived for others differ.
    context_header: Vec<u8>,
}

fn failed(_: Unspecified) -> Exception {
    cryptographic("Error occurred during a cryptographic operation.")
}

/// Random bytes for keys.
pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    rand::fill(&mut bytes).map_err(failed)?;
    Ok(bytes)
}

/// The end of a buffer, which the cipher encrypts and pads in place.
struct Tail<'a> {
    buffer: &'a mut Vec<u8>,
    start: usize,
}

impl AsMut<[u8]> for Tail<'_> {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.buffer[self.start..]
    }
}

impl<'b> Extend<&'b u8> for Tail<'_> {
    fn extend<T: IntoIterator<Item = &'b u8>>(&mut self, bytes: T) {
        self.buffer.extend(bytes);
    }
}

/// The KDF of SP 800-108 in counter mode with HMAC-SHA512.
fn derive(key: &hmac::Key, label: &[u8], context: [&[u8]; 2], output: &mut [u8]) {
    let bits = (output.len() as u32 * 8).to_be_bytes();
    for (i, block) in output.chunks_mut(64).enumerate() {
        let mut hmac = hmac::Context::with_key(key);
        for part in [&(i as u32 + 1).to_be_bytes(), label, &[0], context[0], context[1], &bits] {
            hmac.update(part);
        }
        block.copy_from_slice(&hmac.sign().as_ref()[..block.len()]);
    }
}

impl Encryptor {
    pub fn new(configuration: AuthenticatedEncryptorConfiguration, master_key: &[u8]) -> Result<Self> {
        if master_key.len() < MIN_MASTER_KEY_LENGTH {
            return Err(cryptographic("The master key is too short."));
        }
        let mut encryptor = Self {
            configuration,
            // The context header comes from keys derived from an empty key.
            master_key: hmac::Key::new(hmac::HMAC_SHA512, &[]),
            context_header: Vec::new(),
        };
        encryptor.context_header = encryptor.create_context_header()?;
        encryptor.master_key = hmac::Key::new(hmac::HMAC_SHA512, master_key);
        Ok(encryptor)
    }

    fn create_context_header(&self) -> Result<Vec<u8>> {
        let AuthenticatedEncryptorConfiguration { encryption_algorithm, validation_algorithm } = self.configuration;
        let mut keys = [0; MAX_DERIVED_LENGTH];
        let (encryption_key, validation_key) = self.derive_keys(&[], &[], &mut keys);
        let mut header = Vec::new();
        let number = |header: &mut Vec<u8>, value: usize| header.extend((value as u32).to_be_bytes());
        header.extend([0, u8::from(encryption_algorithm.is_gcm())]);
        number(&mut header, encryption_algorithm.key_length());
        if encryption_algorithm.is_gcm() {
            number(&mut header, aead::NONCE_LEN);
            number(&mut header, BLOCK_LENGTH);
            number(&mut header, aead::MAX_TAG_LEN);
            let nonce = aead::Nonce::assume_unique_for_key([0; aead::NONCE_LEN]);
            let tag = self.gcm(encryption_key)?.seal_in_place_separate_tag(nonce, aead::Aad::empty(), &mut []);
            header.extend(tag.map_err(failed)?.as_ref());
        } else {
            number(&mut header, BLOCK_LENGTH);
            number(&mut header, validation_algorithm.length());
            number(&mut header, validation_algorithm.length());
            let mut block = Vec::new();
            let iv = EncryptionContext::Iv128(FixedLength::from([0; cipher::AES_CBC_IV_LEN]));
            PaddedBlockEncryptingKey::cbc_pkcs7(self.cbc(encryption_key)?)
                .and_then(|key| key.less_safe_encrypt(&mut block, iv))
                .map_err(failed)?;
            header.extend(block);
            header.extend(hmac::sign(&validation_key, &[]).as_ref());
        }
        Ok(header)
    }

    /// The keys that encrypt and validate one payload.
    fn derive_keys<'k>(
        &self,
        additional_data: &[u8],
        key_modifier: &[u8],
        keys: &'k mut [u8; MAX_DERIVED_LENGTH],
    ) -> (&'k [u8], hmac::Key) {
        let AuthenticatedEncryptorConfiguration { encryption_algorithm, validation_algorithm } = self.configuration;
        let validation_length = if encryption_algorithm.is_gcm() { 0 } else { validation_algorithm.length() };
        let keys = &mut keys[..encryption_algorithm.key_length() + validation_length];
        derive(&self.master_key, additional_data, [&self.context_header, key_modifier], keys);
        let (encryption, validation) = keys.split_at(encryption_algorithm.key_length());
        (encryption, hmac::Key::new(validation_algorithm.hmac(), validation))
    }

    fn cbc(&self, key: &[u8]) -> Result<UnboundCipherKey> {
        let algorithm = match key.len() {
            16 => &AES_128,
            24 => &AES_192,
            _ => &AES_256,
        };
        UnboundCipherKey::new(algorithm, key).map_err(failed)
    }

    fn gcm(&self, key: &[u8]) -> Result<aead::LessSafeKey> {
        let algorithm = match key.len() {
            16 => &aead::AES_128_GCM,
            24 => &aead::AES_192_GCM,
            _ => &aead::AES_256_GCM,
        };
        Ok(aead::LessSafeKey::new(aead::UnboundKey::new(algorithm, key).map_err(failed)?))
    }

    /// Encrypts `plaintext` and returns it after `prefix`. Decrypting needs
    /// the same `additional_data`.
    pub fn encrypt(&self, plaintext: &[u8], additional_data: &[u8], prefix: &[u8]) -> Result<Vec<u8>> {
        let mut output = Vec::with_capacity(
            prefix.len()
                + KEY_MODIFIER_LENGTH
                + 2 * BLOCK_LENGTH
                + plaintext.len()
                + ValidationAlgorithm::HmacSha512.length(),
        );
        output.extend(prefix);
        let key_modifier: [u8; KEY_MODIFIER_LENGTH] = random()?;
        output.extend(key_modifier);
        let mut keys = [0; MAX_DERIVED_LENGTH];
        let (encryption_key, validation_key) = self.derive_keys(additional_data, &key_modifier, &mut keys);
        let iv_start = output.len();
        if self.configuration.encryption_algorithm.is_gcm() {
            let nonce: [u8; aead::NONCE_LEN] = random()?;
            output.extend(nonce);
            let start = output.len();
            output.extend(plaintext);
            let nonce = aead::Nonce::assume_unique_for_key(nonce);
            let tag =
                self.gcm(encryption_key)?.seal_in_place_separate_tag(nonce, aead::Aad::empty(), &mut output[start..]);
            output.extend(tag.map_err(failed)?.as_ref());
        } else {
            let iv: [u8; cipher::AES_CBC_IV_LEN] = random()?;
            output.extend(iv);
            let start = output.len();
            output.extend(plaintext);
            let iv = EncryptionContext::Iv128(FixedLength::from(iv));
            PaddedBlockEncryptingKey::cbc_pkcs7(self.cbc(encryption_key)?)
                .and_then(|key| key.less_safe_encrypt(&mut Tail { buffer: &mut output, start }, iv))
                .map_err(failed)?;
            let tag = hmac::sign(&validation_key, &output[iv_start..]);
            output.extend(tag.as_ref());
        }
        Ok(output)
    }

    /// Decrypts what [`encrypt`](Self::encrypt) returned after the prefix.
    pub fn decrypt(&self, payload: &[u8], additional_data: &[u8]) -> Result<Vec<u8>> {
        let (key_modifier, rest) = payload.split_at_checked(KEY_MODIFIER_LENGTH).ok_or_else(invalid_payload)?;
        let mut keys = [0; MAX_DERIVED_LENGTH];
        let (encryption_key, validation_key) = self.derive_keys(additional_data, key_modifier, &mut keys);
        let invalid = |_: Unspecified| invalid_payload();
        if self.configuration.encryption_algorithm.is_gcm() {
            let (nonce, ciphertext) = rest.split_at_checked(aead::NONCE_LEN).ok_or_else(invalid_payload)?;
            let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(invalid)?;
            let mut buffer = ciphertext.to_vec();
            let length =
                self.gcm(encryption_key)?.open_in_place(nonce, aead::Aad::empty(), &mut buffer).map_err(invalid)?.len();
            buffer.truncate(length);
            return Ok(buffer);
        }
        let tag_start =
            rest.len().checked_sub(self.configuration.validation_algorithm.length()).ok_or_else(invalid_payload)?;
        let (encrypted, tag) = rest.split_at(tag_start);
        // First, so that the padding is only looked at in payloads of ours.
        hmac::verify(&validation_key, encrypted, tag).map_err(invalid)?;
        let (iv, ciphertext) = encrypted.split_first_chunk().ok_or_else(invalid_payload)?;
        let iv = DecryptionContext::Iv128(FixedLength::<{ cipher::AES_CBC_IV_LEN }>::from(*iv));
        let mut buffer = ciphertext.to_vec();
        let length = PaddedBlockDecryptingKey::cbc_pkcs7(self.cbc(encryption_key)?)
            .and_then(|key| key.decrypt(&mut buffer, iv).map(|plaintext| plaintext.len()))
            .map_err(invalid)?;
        buffer.truncate(length);
        Ok(buffer)
    }
}

impl fmt::Debug for Encryptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never the key.
        self.configuration.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_system::ExceptionKind;

    fn configurations() -> impl Iterator<Item = AuthenticatedEncryptorConfiguration> {
        EncryptionAlgorithm::ALL.into_iter().flat_map(|encryption_algorithm| {
            [ValidationAlgorithm::HmacSha256, ValidationAlgorithm::HmacSha512].map(|validation_algorithm| {
                AuthenticatedEncryptorConfiguration { encryption_algorithm, validation_algorithm }
            })
        })
    }

    #[test]
    fn round_trips_and_notices_every_change() {
        for configuration in configurations() {
            let encryptor = Encryptor::new(configuration, &[7; 64]).unwrap();
            for length in [0, 1, 15, 16, 17, 100] {
                let plaintext: Vec<u8> = (0..length).collect();
                let payload = encryptor.encrypt(&plaintext, b"aad", b"prefix").unwrap();
                let payload = payload.strip_prefix(b"prefix").unwrap();
                assert_eq!(encryptor.decrypt(payload, b"aad").unwrap(), plaintext, "{configuration:?}");
                assert_ne!(encryptor.encrypt(&plaintext, b"aad", b"").unwrap(), payload);

                let refused = |payload: &[u8], additional_data: &[u8]| {
                    let error = encryptor.decrypt(payload, additional_data).unwrap_err();
                    assert_eq!(error.kind(), &ExceptionKind::CryptographicException);
                    assert!(error.message().starts_with("The payload was invalid."), "{error}");
                };
                refused(payload, b"other");
                for i in 0..payload.len() {
                    let mut changed = payload.to_vec();
                    changed[i] ^= 1;
                    refused(&changed, b"aad");
                    refused(&payload[..i], b"aad");
                }
                refused(&[payload, &[0]].concat(), b"aad");
            }
        }
    }

    #[test]
    fn short_master_keys_are_refused() {
        for key in [&[] as &[u8], &[1; 31]] {
            assert!(Encryptor::new(AuthenticatedEncryptorConfiguration::default(), key).is_err());
        }
    }

    /// The example of .NET's documentation of context headers.
    #[test]
    fn context_header_of_aes_192_cbc() {
        let configuration = AuthenticatedEncryptorConfiguration {
            encryption_algorithm: EncryptionAlgorithm::Aes192Cbc,
            ..Default::default()
        };
        let header = Encryptor::new(configuration, &[1; 64]).unwrap().context_header;
        let expected = "00000000001800000010000000200000002\
                        0F474B1872B3B53E4721DE19C0841DB6FD4791184B996092EE1202F36E8608FA8FBD98ABDFF5402F264B1D72115\
                        36220C";
        assert_eq!(header.iter().map(|b| format!("{b:02X}")).collect::<String>(), expected);
    }
}
