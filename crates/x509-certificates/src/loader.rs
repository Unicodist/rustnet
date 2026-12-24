//! Reading certificates and keys from files.

use crate::X509Certificate2;
use crate::certificate::error;
use pkcs8::EncryptedPrivateKeyInfo;
use pkcs8::der::Decode;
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
        certificate(data, None)
    }

    /// `LoadCertificateFromFile(path)`
    pub fn load_certificate_from_file(path: impl AsRef<Path>) -> Result<X509Certificate2> {
        Self::load_certificate(&read(path.as_ref())?)
    }

    /// `LoadPkcs12(data, password)`: the first certificate with a private
    /// key, and the certificates that lead from it to its root, from the
    /// contents of a `.pfx` or `.p12` file. Without private keys, the first
    /// certificate.
    ///
    /// The limits are those of .NET's `Pkcs12LoaderLimits.Defaults`: a file
    /// may have 200 certificates and 200 keys, and ask for 300,000
    /// iterations to derive a key from the password.
    pub fn load_pkcs12(data: &[u8], password: Option<&str>) -> Result<X509Certificate2> {
        crate::pkcs12::load(data, password.unwrap_or_default())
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

/// `cert`, in PEM or DER.
pub(crate) fn certificate(cert: &[u8], key: Option<PrivateKeyDer<'static>>) -> Result<X509Certificate2> {
    if is_pem(cert) {
        return pem_certificate(cert, key);
    }
    X509Certificate2::from_parts(CertificateDer::from(cert.to_vec()), key, Vec::new())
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
        error("The key contents do not contain a PEM with an ENCRYPTED PRIVATE KEY label, or the content is malformed.")
    };
    let block = &pem[find(pem, ENCRYPTED).ok_or_else(missing)?..];
    let block = &block[..find(block, ENCRYPTED_END).ok_or_else(missing)? + ENCRYPTED_END.len()];
    let text = std::str::from_utf8(block).map_err(|_| missing())?;
    let (_, document) = pkcs8::Document::from_pem(text).map_err(|_| missing())?;
    let encrypted = crate::pkcs12::check_encrypted_key(document.as_bytes())
        .and_then(|()| EncryptedPrivateKeyInfo::from_der(document.as_bytes()))
        .map_err(|e| error(format!("The encrypted private key is malformed: {e}.")))?;
    let key = encrypted.decrypt(password).map_err(|_| {
        error("The EncryptedPrivateKeyInfo structure was decoded but was not successfully decrypted, the password may be incorrect.")
    })?;
    Ok(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.as_bytes().to_vec())))
}
