//! PKCS#12 (PFX) files, RFC 7292.

use crate::certificate::{X509Certificate2, error};
use crate::name;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockCipher, BlockDecrypt, BlockDecryptMut, KeyInit, KeyIvInit};
use cms::content_info::ContentInfo;
use cms::encrypted_data::EncryptedData;
use der::asn1::{AnyRef, BitStringRef, ContextSpecific, ObjectIdentifier, OctetString, OctetStringRef, UintRef};
use der::{Decode, Encode, Reader, SliceReader};
use hmac::Mac;
use hmac::digest::core_api::BlockSizeUser;
use hmac::digest::{Digest, FixedOutputReset};
use pkcs8::pkcs5::pbes2::{self, Kdf};
use pkcs8::spki::{AlgorithmIdentifierOwned, AlgorithmIdentifierRef};
use pkcs12::cert_type::CertBag;
use pkcs12::kdf::{Pkcs12KeyType, derive_key};
use pkcs12::mac_data::MacData;
use pkcs12::pbe_params::{EncryptedPrivateKeyInfo, Pkcs12PbeParams};
use pkcs12::pfx::Pfx;
use pkcs12::safe_bag::{SafeBag, SafeContents};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustnet_system::{Exception, Result};
use sha1::Sha1;
use sha2::{Sha256, Sha384, Sha512};
use x509_parser::certificate::X509Certificate;
use zeroize::Zeroizing;

const DATA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.1");
const ENCRYPTED_DATA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.6");
const LOCAL_KEY_ID: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.21");
const PBES2: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.5.13");
const SHA1: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.14.3.2.26");
const SHA256: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.1");
const SHA384: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.2");
const SHA512: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.3");
const DES_EDE3_CBC: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.3.7");
const RSA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");
const EC: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.2.1");

/// `Pkcs12LoaderLimits.Defaults`
const MAX_ITERATIONS: u32 = 300_000;
const MAX_TOTAL_ITERATIONS: u32 = 1_000_000;
const MAX_CERTIFICATES: usize = 200;
const MAX_KEYS: usize = 200;
/// Of bags in bags, which each copy what is in them.
const MAX_DEPTH: usize = 10;

fn invalid(inner: impl std::fmt::Display) -> Exception {
    error(format!("The PKCS#12 data is invalid: {inner}."))
}

fn unsupported(algorithm: ObjectIdentifier) -> Exception {
    error(format!("The PKCS#12 data uses the unsupported algorithm {algorithm}."))
}

fn wrong_password() -> Exception {
    error("The certificate data cannot be read with the provided password, the password may be incorrect.")
}

fn over(limit: &str) -> Exception {
    error(format!("The PKCS#12 data exceeds the limit '{limit}'."))
}

struct Password<'a> {
    text: &'a str,
    /// For the key derivation of PKCS#12 itself: UTF-16 that ends with a
    /// zero, or nothing at all.
    utf16: Zeroizing<Vec<u8>>,
    /// Iterations left for decryption.
    iterations: u32,
}

struct Bagged<T> {
    value: T,
    local_key_id: Option<Vec<u8>>,
}

#[derive(Default)]
struct Contents {
    certificates: Vec<Bagged<CertificateDer<'static>>>,
    /// PKCS#8
    keys: Vec<Bagged<Zeroizing<Vec<u8>>>>,
}

pub(crate) fn load(data: &[u8], password: &str) -> Result<X509Certificate2> {
    let pfx = Pfx::from_der(data).map_err(invalid)?;
    if pfx.auth_safe.content_type != DATA {
        return Err(unsupported(pfx.auth_safe.content_type));
    }
    let content = pfx.auth_safe.content.decode_as::<OctetString>().map_err(invalid)?;
    let utf16 = check_password(pfx.mac_data.as_ref(), content.as_bytes(), password)?;
    let mut password = Password { text: password, utf16, iterations: MAX_TOTAL_ITERATIONS };

    let mut contents = Contents::default();
    for safe in Vec::<ContentInfo>::from_der(content.as_bytes()).map_err(invalid)? {
        let bags = match safe.content_type {
            DATA => Zeroizing::new(safe.content.decode_as::<OctetString>().map_err(invalid)?.into_bytes()),
            ENCRYPTED_DATA => {
                let data = safe.content.to_der().and_then(|der| EncryptedData::from_der(&der)).map_err(invalid)?;
                let Some(encrypted) = data.enc_content_info.encrypted_content else { continue };
                password.decrypt(&data.enc_content_info.content_enc_alg, encrypted.as_bytes())?
            }
            other => return Err(unsupported(other)),
        };
        contents.read(&bags, &mut password)?;
    }
    contents.into_certificate()
}

/// Checks that the contents are what was written with this password, and
/// returns the form of it that was used.
fn check_password(mac: Option<&MacData>, content: &[u8], password: &str) -> Result<Zeroizing<Vec<u8>>> {
    let terminated = Zeroizing::new(password.encode_utf16().chain([0]).flat_map(u16::to_be_bytes).collect::<Vec<_>>());
    let Some(mac) = mac else { return Ok(terminated) };
    let rounds = iterations(mac.iterations)?;
    if rounds > MAX_ITERATIONS {
        return Err(over("MacIterationLimit"));
    }
    let matches = |password: &[u8]| match mac.mac.algorithm.oid {
        SHA1 => mac_matches::<Sha1>(mac, password, content),
        SHA256 => mac_matches::<Sha256>(mac, password, content),
        SHA384 => mac_matches::<Sha384>(mac, password, content),
        SHA512 => mac_matches::<Sha512>(mac, password, content),
        other => Err(unsupported(other)),
    };
    if matches(&terminated)? {
        return Ok(terminated);
    }
    // Programs don't agree on what no password is.
    if password.is_empty() && matches(&[])? {
        return Ok(Zeroizing::default());
    }
    Err(wrong_password())
}

fn mac_matches<D>(mac: &MacData, password: &[u8], content: &[u8]) -> Result<bool>
where
    D: Digest + FixedOutputReset + BlockSizeUser + Clone,
{
    let salt = mac.mac_salt.as_bytes();
    let size = <D as Digest>::output_size();
    let key = Zeroizing::new(derive_key::<D>(password, salt, Pkcs12KeyType::Mac, mac.iterations, size));
    let mut hmac = <hmac::SimpleHmac<D> as Mac>::new_from_slice(&key).map_err(invalid)?;
    hmac.update(content);
    Ok(hmac.verify_slice(mac.mac.digest.as_bytes()).is_ok())
}

fn iterations(count: i32) -> Result<u32> {
    u32::try_from(count).ok().filter(|count| *count > 0).ok_or_else(|| invalid("the iteration count is not positive"))
}

impl Password<'_> {
    fn count(&mut self, iterations: u32) -> Result<()> {
        if iterations > MAX_ITERATIONS {
            return Err(over("IndividualKdfIterationLimit"));
        }
        self.iterations = self.iterations.checked_sub(iterations).ok_or_else(|| over("TotalKdfIterationLimit"))?;
        Ok(())
    }

    fn decrypt(&mut self, algorithm: &AlgorithmIdentifierOwned, data: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let parameters = algorithm.parameters.as_ref().ok_or_else(|| invalid("an algorithm has no parameters"))?;
        let parameters = parameters.to_der().map_err(invalid)?;
        match algorithm.oid {
            PBES2 => {
                check_pbes2(&parameters).map_err(invalid)?;
                let parameters = pbes2::Parameters::from_der(&parameters).map_err(invalid)?;
                match &parameters.kdf {
                    Kdf::Pbkdf2(kdf) => self.count(kdf.iteration_count)?,
                    other => return Err(unsupported(other.oid())),
                }
                parameters.decrypt(self.text, data).map(Zeroizing::new).map_err(|_| wrong_password())
            }
            pkcs12::PKCS_12_PBE_WITH_SHAAND3_KEY_TRIPLE_DES_CBC => self.pbes1::<des::TdesEde3>(&parameters, data, 24),
            pkcs12::PKCS_12_PBEWITH_SHAAND40_BIT_RC2_CBC => self.pbes1::<rc2::Rc2>(&parameters, data, 5),
            other => Err(unsupported(other)),
        }
    }

    /// What Windows and old versions of OpenSSL write.
    fn pbes1<C>(&mut self, parameters: &[u8], data: &[u8], key_size: usize) -> Result<Zeroizing<Vec<u8>>>
    where
        C: KeyInit + BlockCipher + BlockDecrypt,
        cbc::Decryptor<C>: KeyIvInit + BlockDecryptMut,
    {
        let parameters = Pkcs12PbeParams::from_der(parameters).map_err(invalid)?;
        self.count(iterations(parameters.iterations)?)?;
        let derive = |id, size| {
            let salt = parameters.salt.as_bytes();
            Zeroizing::new(derive_key::<Sha1>(&self.utf16, salt, id, parameters.iterations, size))
        };
        let (key, iv) = (derive(Pkcs12KeyType::EncryptionKey, key_size), derive(Pkcs12KeyType::Iv, 8));
        let cipher = cbc::Decryptor::<C>::new_from_slices(&key, &iv).map_err(invalid)?;
        cipher.decrypt_padded_vec_mut::<Pkcs7>(data).map(Zeroizing::new).map_err(|_| wrong_password())
    }
}

impl Contents {
    fn read(&mut self, bags: &[u8], password: &mut Password<'_>) -> Result<()> {
        // Bags can hold more bags.
        let nested = |bags: SafeContents, depth| bags.into_iter().rev().map(move |bag| (bag, depth));
        let mut unread: Vec<_> = nested(SafeContents::from_der(bags).map_err(invalid)?, 0).collect();
        while let Some((bag, depth)) = unread.pop() {
            match bag.bag_id {
                pkcs12::PKCS_12_CERT_BAG_OID => {
                    let value = unwrap::<CertBag>(&bag)?;
                    if value.cert_id != pkcs12::PKCS_12_X509_CERT_OID {
                        continue;
                    }
                    if self.certificates.len() == MAX_CERTIFICATES {
                        return Err(over("MaxCertificates"));
                    }
                    let value = CertificateDer::from(value.cert_value.into_bytes());
                    self.certificates.push(Bagged { value, local_key_id: local_key_id(&bag) });
                }
                pkcs12::PKCS_12_KEY_BAG_OID | pkcs12::PKCS_12_PKCS8_KEY_BAG_OID => {
                    if self.keys.len() == MAX_KEYS {
                        return Err(over("MaxKeys"));
                    }
                    let value = if bag.bag_id == pkcs12::PKCS_12_KEY_BAG_OID {
                        Zeroizing::new(unwrap::<der::Any>(&bag)?.to_der().map_err(invalid)?)
                    } else {
                        let value = unwrap::<EncryptedPrivateKeyInfo>(&bag)?;
                        password.decrypt(&value.encryption_algorithm, value.encrypted_data.as_bytes())?
                    };
                    self.keys.push(Bagged { value, local_key_id: local_key_id(&bag) });
                }
                pkcs12::PKCS_12_SAFE_CONTENTS_BAG_OID => {
                    if depth == MAX_DEPTH {
                        return Err(invalid("its contents are nested too deeply"));
                    }
                    unread.extend(nested(unwrap(&bag)?, depth + 1));
                }
                // Secrets and revocation lists.
                _ => {}
            }
        }
        Ok(())
    }

    fn into_certificate(self) -> Result<X509Certificate2> {
        let parsed = self
            .certificates
            .iter()
            .map(|bagged| x509_parser::parse_x509_certificate(&bagged.value).map(|(_, parsed)| parsed))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| error(format!("A certificate in the PKCS#12 data is not valid X.509: {e}.")))?;
        if parsed.is_empty() {
            return Err(error("The PKCS#12 data contains no certificate."));
        }
        let paired = self.keys.iter().find_map(|key| Some((self.owner(key, &parsed)?, &key.value)));
        let (first, key) = match paired {
            Some((certificate, key)) => (certificate, Some(key)),
            None if self.keys.is_empty() => (0, None),
            None => return Err(error("The private key in the PKCS#12 data belongs to none of its certificates.")),
        };
        // From issuer to issuer. Two authorities can have signed each other.
        let names: Vec<_> = parsed.iter().map(|c| (name::format(c.subject()), name::format(c.issuer()))).collect();
        let mut path = vec![first];
        while let Some(next) = issuer(&names, path[path.len() - 1]).filter(|next| !path.contains(next)) {
            path.push(next);
        }
        let mut chain = path.into_iter().map(|i| self.certificates[i].value.clone());
        let certificate = chain.next().unwrap_or_else(|| self.certificates[first].value.clone());
        let key = key.map(|key| PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.to_vec())));
        X509Certificate2::from_parts(certificate, key, chain.collect())
    }

    /// The certificate `key` belongs to.
    fn owner(&self, key: &Bagged<Zeroizing<Vec<u8>>>, parsed: &[X509Certificate<'_>]) -> Option<usize> {
        if let Some(id) = &key.local_key_id {
            if let Some(i) = self.certificates.iter().position(|other| other.local_key_id.as_ref() == Some(id)) {
                return Some(i);
            }
        }
        match public_key(&key.value) {
            Some(public) => parsed.iter().position(|other| *other.public_key().subject_public_key.data == *public),
            // It doesn't say, so there must be only one possibility.
            None => (self.keys.len() == 1 && parsed.len() == 1).then_some(0),
        }
    }
}

/// Who issued certificate `i`, unless it did so itself, by the names of the
/// subjects and issuers. As text, because the same name can be encoded in
/// different ways.
fn issuer(names: &[(String, String)], i: usize) -> Option<usize> {
    let (subject, issuer) = &names[i];
    if subject.eq_ignore_ascii_case(issuer) {
        return None;
    }
    names.iter().position(|(subject, _)| subject.eq_ignore_ascii_case(issuer))
}

/// pkcs5 panics when the initialization vector of Triple DES is too short,
/// or when scrypt has no cost.
pub(crate) fn check_pbes2(parameters: &[u8]) -> der::Result<()> {
    SliceReader::new(parameters)?.sequence(|reader| {
        let derivation = AlgorithmIdentifierRef::decode(reader)?;
        if let Some(parameters) = derivation.parameters.filter(|_| derivation.oid == pbes2::SCRYPT_OID) {
            parameters.sequence(|reader| {
                let _salt = OctetStringRef::decode(reader)?;
                let cost = u64::decode(reader)?;
                reader.read_slice(reader.remaining_len())?;
                if cost == 0 { Err(der::Tag::Integer.value_error()) } else { Ok(()) }
            })?;
        }
        let encryption = AlgorithmIdentifierRef::decode(reader)?;
        if let Some(parameters) = encryption.parameters.filter(|_| encryption.oid == DES_EDE3_CBC) {
            if parameters.decode_as::<OctetStringRef<'_>>()?.as_bytes().len() != 8 {
                return Err(der::Tag::OctetString.length_error());
            }
        }
        reader.read_slice(reader.remaining_len())?;
        Ok(())
    })
}

/// Checks an `EncryptedPrivateKeyInfo`.
pub(crate) fn check_encrypted_key(key: &[u8]) -> der::Result<()> {
    SliceReader::new(key)?.sequence(|reader| {
        let algorithm = AlgorithmIdentifierRef::decode(reader)?;
        if let Some(parameters) = algorithm.parameters.filter(|_| algorithm.oid == PBES2) {
            check_pbes2(&parameters.to_der()?)?;
        }
        reader.read_slice(reader.remaining_len())?;
        Ok(())
    })
}

/// The contents of a bag, inside its `[0]`.
fn unwrap<T: for<'a> Decode<'a> + der::Tagged>(bag: &SafeBag) -> Result<T> {
    ContextSpecific::<T>::from_der(&bag.bag_value).map(|value| value.value).map_err(invalid)
}

fn local_key_id(bag: &SafeBag) -> Option<Vec<u8>> {
    let attribute = bag.bag_attributes.as_ref()?.iter().find(|attribute| attribute.oid == LOCAL_KEY_ID)?;
    Some(attribute.values.get(0)?.decode_as::<OctetString>().ok()?.into_bytes())
}

/// The public key as certificates hold it, when the PKCS#8 private key says
/// what it is.
fn public_key(pkcs8: &[u8]) -> Option<Vec<u8>> {
    let info = pkcs8::PrivateKeyInfo::from_der(pkcs8).ok()?;
    let mut reader = SliceReader::new(info.private_key).ok()?;
    match info.algorithm.oid {
        RSA => reader.sequence(|reader| {
            let _version = UintRef::decode(reader)?;
            let (modulus, exponent) = (UintRef::decode(reader)?, UintRef::decode(reader)?);
            let _private = reader.read_slice(reader.remaining_len())?;
            let mut public = Vec::new();
            der::Header::new(der::Tag::Sequence, (modulus.encoded_len()? + exponent.encoded_len()?)?)?
                .encode_to_vec(&mut public)?;
            modulus.encode_to_vec(&mut public)?;
            exponent.encode_to_vec(&mut public)?;
            Ok(public)
        }),
        EC => reader.sequence(|reader| {
            let _version = UintRef::decode(reader)?;
            let _private = OctetStringRef::decode(reader)?;
            let _curve = ContextSpecific::<AnyRef<'_>>::decode_explicit(reader, der::TagNumber::N0)?;
            let public = ContextSpecific::<BitStringRef<'_>>::decode_explicit(reader, der::TagNumber::N1)?;
            public.map(|public| public.value.raw_bytes().to_vec()).ok_or_else(|| der::Tag::BitString.value_error())
        }),
        _ => return None,
    }
    .ok()
}
