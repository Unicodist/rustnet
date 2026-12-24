//! Reading certificates and keys from files.

use crate::X509Certificate2;
use crate::certificate::error;
use p12_keystore::{KeyStore, KeyStoreEntry};
use pkcs8::EncryptedPrivateKeyInfo;
use rustls_pki_types::pem::{self, PemObject};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustnet_system::{Exception, Result};
use std::path::Path;
use zeroize::Zeroizing;

/// `X509CertificateLoader`: loads certificates from DER, PEM and PKCS#12
/// (PFX) data.
pub struct X509CertificateLoader;

impl X509CertificateLoader {
    /// `LoadCertificate(data)`: a certificate without a private key, from
    /// DER or PEM.
    pub fn load_certificate(data: &[u8]) -> Result<X509Certificate2> {
        if is_pem(data) {
            return pem_certificate(data, None);
        }
        X509Certificate2::from_parts(CertificateDer::from(data.to_vec()), None, Vec::new())
    }

    /// `LoadCertificateFromFile(path)`
    pub fn load_certificate_from_file(path: impl AsRef<Path>) -> Result<X509Certificate2> {
        Self::load_certificate(&read(path.as_ref())?)
    }

    /// `LoadPkcs12(data, password)`: a certificate with its private key and
    /// chain, from the contents of a `.pfx` or `.p12` file.
    pub fn load_pkcs12(data: &[u8], password: Option<&str>) -> Result<X509Certificate2> {
        let store = KeyStore::from_pkcs12(data, password.unwrap_or_default()).map_err(|inner| match inner {
            p12_keystore::error::Error::MacError(_) => {
                error("The certificate data cannot be read with the provided password, the password may be incorrect.")
            }
            inner => error(format!("The PKCS#12 data is invalid or uses an unsupported algorithm: {inner}.")),
        })?;
        if let Some((_, entry)) = store.private_key_chain() {
            let mut certificates = entry.chain().iter().map(|c| CertificateDer::from(c.as_der().to_vec()));
            if let Some(certificate) = certificates.next() {
                let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(entry.key().to_vec()));
                return X509Certificate2::from_parts(certificate, Some(key), certificates.collect());
            }
        }
        let certificate = store.entries().find_map(|(_, entry)| match entry {
            KeyStoreEntry::Certificate(certificate) => Some(certificate.as_der().to_vec()),
            _ => None,
        });
        match certificate {
            Some(certificate) => X509Certificate2::from_parts(certificate.into(), None, Vec::new()),
            None => Err(error("The PKCS#12 data contains no certificate with a private key.")),
        }
    }

    /// `LoadPkcs12FromFile(path, password)`
    pub fn load_pkcs12_from_file(path: impl AsRef<Path>, password: Option<&str>) -> Result<X509Certificate2> {
        Self::load_pkcs12(&read(path.as_ref())?, password)
    }
}

fn is_pem(data: &[u8]) -> bool {
    data.windows(11).any(|window| window == b"-----BEGIN ")
}

/// The file, wiped from memory when dropped: it may hold a private key.
pub(crate) fn read(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    std::fs::read(path).map(Zeroizing::new).map_err(|inner| {
        let missing = inner.kind() == std::io::ErrorKind::NotFound;
        let path = path.display();
        if missing {
            Exception::file_not_found(format!("Could not find file '{path}'."))
        } else {
            Exception::from(std::io::Error::new(inner.kind(), format!("Could not read '{path}': {inner}")))
        }
    })
}

pub(crate) fn pem_certificate(pem: &[u8], key: Option<PrivateKeyDer<'static>>) -> Result<X509Certificate2> {
    let mut certificates = CertificateDer::pem_slice_iter(pem)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| error(format!("The certificate contents are not valid PEM: {e}.")))?
        .into_iter();
    let certificate = certificates.next().ok_or_else(|| {
        error("The certificate contents do not contain a PEM with a CERTIFICATE label, or the content is malformed.")
    })?;
    X509Certificate2::from_parts(certificate, key, certificates.collect())
}

pub(crate) fn pem_key(pem: &[u8]) -> Result<PrivateKeyDer<'static>> {
    PrivateKeyDer::from_pem_slice(pem).map_err(|e| match e {
        pem::Error::NoItemsFound if find(pem, ENCRYPTED).is_some() => {
            error("The private key is encrypted. Give its password, or use create_from_encrypted_pem.")
        }
        pem::Error::NoItemsFound => {
            error("The key contents do not contain a PEM with a private key, or the content is malformed.")
        }
        e => error(format!("The key contents are not valid PEM: {e}.")),
    })
}

const ENCRYPTED: &str = "-----BEGIN ENCRYPTED PRIVATE KEY-----";
const ENCRYPTED_END: &str = "-----END ENCRYPTED PRIVATE KEY-----";

fn find(data: &[u8], text: &str) -> Option<usize> {
    data.windows(text.len()).position(|window| window == text.as_bytes())
}

pub(crate) fn encrypted_pem_key(pem: &[u8], password: &str) -> Result<PrivateKeyDer<'static>> {
    let missing = || {
        error(
            "The key contents do not contain a PEM with an ENCRYPTED PRIVATE KEY label, or the content is malformed.",
        )
    };
    let block = &pem[find(pem, ENCRYPTED).ok_or_else(missing)?..];
    let block = &block[..find(block, ENCRYPTED_END).ok_or_else(missing)? + ENCRYPTED_END.len()];
    let text = std::str::from_utf8(block).map_err(|_| missing())?;
    let (_, document) = pkcs8::Document::from_pem(text).map_err(|_| missing())?;
    let encrypted = EncryptedPrivateKeyInfo::try_from(document.as_bytes())
        .map_err(|e| error(format!("The encrypted private key is malformed: {e}.")))?;
    let key = encrypted.decrypt(password).map_err(|_| {
        error("The EncryptedPrivateKeyInfo structure was decoded but was not successfully decrypted, the password may be incorrect.")
    })?;
    Ok(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.as_bytes().to_vec())))
}
