//! `X509Certificate2`.

use crate::{loader, name};
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use rustnet_system::{DateTime, DateTimeOffset, Exception, ExceptionKind, Result};
use sha1::{Digest, Sha1};
use std::fmt::{self, Write};
use std::path::Path;
use std::sync::Arc;

/// `X509Certificate2`: a certificate, with its private key when the file
/// had one. Clones share it.
///
/// `Debug` never shows the private key.
#[derive(Clone)]
pub struct X509Certificate2 {
    inner: Arc<Inner>,
}

struct Inner {
    certificate: CertificateDer<'static>,
    private_key: Option<PrivateKeyDer<'static>>,
    chain: Vec<CertificateDer<'static>>,
    subject: String,
    issuer: String,
    serial_number: String,
    /// Seconds since 1970, UTC.
    not_before: i64,
    not_after: i64,
}

pub(crate) fn error(message: impl Into<String>) -> Exception {
    Exception::of_kind(ExceptionKind::CryptographicException, message.into())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut hex, byte| {
        let _ = write!(hex, "{byte:02X}");
        hex
    })
}

impl X509Certificate2 {
    /// `CreateFromPem(certPem, keyPem)`: a certificate from PEM text. The
    /// first certificate is the one; the others are its
    /// [`chain`](Self::chain).
    ///
    /// The key may be PKCS#8 (`PRIVATE KEY`), PKCS#1 (`RSA PRIVATE KEY`) or
    /// SEC 1 (`EC PRIVATE KEY`), and may come from `cert_pem` itself.
    pub fn create_from_pem(cert_pem: &str, key_pem: &str) -> Result<Self> {
        let key = loader::pem_key(key_pem.as_bytes())?;
        loader::pem_certificate(cert_pem.as_bytes(), Some(key))
    }

    /// `CreateFromPemFile(certPemFilePath, keyPemFilePath)`: without a key
    /// file, the key is in the certificate's file. With one, the
    /// certificate may also be DER.
    pub fn create_from_pem_file(cert_path: impl AsRef<Path>, key_path: Option<impl AsRef<Path>>) -> Result<Self> {
        let certificate = loader::read(cert_path.as_ref())?;
        let key = match key_path {
            Some(path) => loader::pem_key(&loader::read(path.as_ref())?)?,
            None => loader::pem_key(&certificate)?,
        };
        loader::certificate(&certificate, Some(key))
    }

    /// `CreateFromEncryptedPem(certPem, keyPem, password)`: the key is an
    /// `ENCRYPTED PRIVATE KEY`.
    pub fn create_from_encrypted_pem(cert_pem: &str, key_pem: &str, password: &str) -> Result<Self> {
        let key = loader::encrypted_pem_key(key_pem.as_bytes(), password)?;
        loader::pem_certificate(cert_pem.as_bytes(), Some(key))
    }

    /// `CreateFromEncryptedPemFile(certPemFilePath, password, keyPemFilePath)`
    pub fn create_from_encrypted_pem_file(
        cert_path: impl AsRef<Path>,
        password: &str,
        key_path: Option<impl AsRef<Path>>,
    ) -> Result<Self> {
        let certificate = loader::read(cert_path.as_ref())?;
        let key = match key_path {
            Some(path) => loader::encrypted_pem_key(&loader::read(path.as_ref())?, password)?,
            None => loader::encrypted_pem_key(&certificate, password)?,
        };
        loader::certificate(&certificate, Some(key))
    }

    pub(crate) fn from_parts(
        certificate: CertificateDer<'static>,
        private_key: Option<PrivateKeyDer<'static>>,
        chain: Vec<CertificateDer<'static>>,
    ) -> Result<Self> {
        let (rest, parsed) = x509_parser::parse_x509_certificate(&certificate)
            .map_err(|e| error(format!("The certificate is not valid X.509: {e}.")))?;
        if !rest.is_empty() {
            return Err(error("The certificate is not valid X.509: there is data after it."));
        }
        let (subject, issuer) = (name::format(parsed.subject()), name::format(parsed.issuer()));
        let serial_number = hex(parsed.raw_serial());
        let (not_before, not_after) =
            (parsed.validity().not_before.timestamp(), parsed.validity().not_after.timestamp());
        Ok(Self {
            inner: Arc::new(Inner {
                certificate,
                private_key,
                chain,
                subject,
                issuer,
                serial_number,
                not_before,
                not_after,
            }),
        })
    }

    /// `Subject`: whom the certificate is for, such as `CN=example.com`.
    pub fn subject(&self) -> &str {
        &self.inner.subject
    }

    /// `Issuer`: who signed it.
    pub fn issuer(&self) -> &str {
        &self.inner.issuer
    }

    /// `SerialNumber`, in hexadecimal.
    pub fn serial_number(&self) -> &str {
        &self.inner.serial_number
    }

    /// `Thumbprint`: the SHA-1 hash of the certificate, in hexadecimal.
    pub fn thumbprint(&self) -> String {
        hex(&Sha1::digest(&self.inner.certificate))
    }

    /// `NotBefore`: when it becomes valid, in local time.
    pub fn not_before(&self) -> DateTime {
        local_time(self.inner.not_before)
    }

    /// `NotAfter`: when it expires, in local time.
    pub fn not_after(&self) -> DateTime {
        local_time(self.inner.not_after)
    }

    /// Whether the certificate is valid now, going by
    /// [`not_before`](Self::not_before) and [`not_after`](Self::not_after).
    pub fn is_current(&self) -> bool {
        let now = DateTimeOffset::utc_now().to_unix_time_seconds();
        (self.inner.not_before..=self.inner.not_after).contains(&now)
    }

    /// `HasPrivateKey`
    pub fn has_private_key(&self) -> bool {
        self.inner.private_key.is_some()
    }

    /// `RawData`: the certificate, DER-encoded.
    pub fn raw_data(&self) -> &[u8] {
        &self.inner.certificate
    }

    /// The certificate for TLS libraries.
    pub fn certificate(&self) -> &CertificateDer<'static> {
        &self.inner.certificate
    }

    /// The private key for TLS libraries.
    pub fn private_key(&self) -> Option<&PrivateKeyDer<'static>> {
        self.inner.private_key.as_ref()
    }

    /// The other certificates in the file: usually the intermediate ones
    /// that lead to a trusted root.
    pub fn chain(&self) -> &[CertificateDer<'static>] {
        &self.inner.chain
    }
}

fn local_time(seconds: i64) -> DateTime {
    DateTimeOffset::from_unix_time_seconds(seconds).map_or(DateTime::MAX_VALUE, |time| time.local_date_time())
}

/// `Equals(other)`: the same certificate, whether or not both have the key.
impl PartialEq for X509Certificate2 {
    fn eq(&self, other: &Self) -> bool {
        self.inner.certificate == other.inner.certificate
    }
}

impl Eq for X509Certificate2 {}

impl fmt::Debug for X509Certificate2 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("X509Certificate2")
            .field("subject", &self.inner.subject)
            .field("thumbprint", &self.thumbprint())
            .field("has_private_key", &self.has_private_key())
            .finish()
    }
}
