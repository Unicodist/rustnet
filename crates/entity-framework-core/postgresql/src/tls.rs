//! Encryption, and the check of the server's certificate.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use rustnet_system::{Exception, Result};
use sha2::{Digest, Sha256, Sha384, Sha512};

use crate::connection_string::{NpgsqlConnectionStringBuilder, SslMode};

fn provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    PROVIDER.get_or_init(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider())).clone()
}

fn read_error(path: &Path, error: impl std::fmt::Display) -> Exception {
    Exception::invalid_operation(format!("The file '{}' can't be used for TLS: {error}", path.display()))
}

fn read_certificates(path: &Path) -> Result<Vec<CertificateDer<'static>>> {
    let certificates =
        CertificateDer::pem_file_iter(path).and_then(Iterator::collect::<std::result::Result<Vec<_>, _>>);
    let certificates = certificates.map_err(|e| read_error(path, e))?;
    if certificates.is_empty() {
        return Err(read_error(path, "it has no certificate in PEM format"));
    }
    Ok(certificates)
}

/// How to encrypt connections with these settings. Reads files, so it blocks.
pub(crate) fn client_config(settings: &NpgsqlConnectionStringBuilder) -> Result<Arc<ClientConfig>> {
    let provider = provider();
    let mut verifier = Verifier { check: Check::Nothing, trusted: Vec::new(), provider: provider.clone() };
    // `Require` with a root certificate checks it, as in libpq.
    let is_checked = matches!(settings.ssl_mode, SslMode::VerifyCA | SslMode::VerifyFull)
        || settings.ssl_mode == SslMode::Require && settings.root_certificate.is_some();
    if is_checked {
        let mut roots = RootCertStore::empty();
        match &settings.root_certificate {
            Some(path) => {
                verifier.trusted = read_certificates(path)?;
                roots.add_parsable_certificates(verifier.trusted.iter().cloned());
            }
            None => {
                roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
            }
        }
        let chain = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone()).build();
        let chain =
            chain.map_err(|e| Exception::invalid_operation(format!("There are no trusted certificates: {e}")))?;
        verifier.check = Check::Chain { chain, with_name: settings.ssl_mode == SslMode::VerifyFull };
    }
    let builder = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| Exception::invalid_operation(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier));
    Ok(Arc::new(match &settings.ssl_certificate {
        Some(path) => {
            let key_path = settings.ssl_key.as_ref().unwrap_or(path);
            let key = PrivateKeyDer::from_pem_file(key_path).map_err(|e| read_error(key_path, e))?;
            builder.with_client_auth_cert(read_certificates(path)?, key).map_err(|e| read_error(path, e))?
        }
        None => builder.with_no_client_auth(),
    }))
}

#[derive(Debug)]
enum Check {
    /// `Prefer` and `Require` only encrypt.
    Nothing,
    Chain {
        chain: Arc<WebPkiServerVerifier>,
        with_name: bool,
    },
}

/// Checks as much of the certificate as the [`SslMode`] says.
#[derive(Debug)]
struct Verifier {
    check: Check,
    /// The certificates of `Root Certificate`. One of them can be that of the
    /// server itself.
    trusted: Vec<CertificateDer<'static>>,
    provider: Arc<CryptoProvider>,
}

fn is_name_error(error: &rustls::Error) -> bool {
    matches!(
        error,
        rustls::Error::InvalidCertificate(
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. }
        )
    )
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let Check::Chain { chain, with_name } = &self.check else { return Ok(ServerCertVerified::assertion()) };
        let error = match chain.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now) {
            Ok(verified) => return Ok(verified),
            Err(error) => error,
        };
        // The name is what the verifier checks last, so the chain is valid.
        if !with_name && is_name_error(&error) {
            return Ok(ServerCertVerified::assertion());
        }
        // A certificate that signs itself is also an authority, which the
        // verifier doesn't accept as a server.
        let is_authority = matches!(
            &error,
            rustls::Error::InvalidCertificate(CertificateError::Other(other))
                if other.to_string().contains("CaUsedAsEndEntity")
        );
        if is_authority && self.trusted.iter().any(|c| c == end_entity) {
            if *with_name {
                let certificate = rustls::server::ParsedCertificate::try_from(end_entity)?;
                rustls::client::verify_server_name(&certificate, server_name)?;
            }
            return Ok(ServerCertVerified::assertion());
        }
        Err(error)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

/// The content of the next DER element, and what follows it.
fn read_der(input: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (&[found, length], rest) = input.split_first_chunk()?;
    if found != tag {
        return None;
    }
    let (length, rest) = if length < 0x80 {
        (usize::from(length), rest)
    } else {
        let (bytes, rest) = rest.split_at_checked(usize::from(length & 0x7F)).filter(|(b, _)| b.len() <= 4)?;
        (bytes.iter().fold(0, |length, byte| length << 8 | usize::from(*byte)), rest)
    };
    rest.split_at_checked(length)
}

const SEQUENCE: u8 = 0x30;
const OBJECT_ID: u8 = 0x06;

/// `tls-server-end-point` of RFC 5929: a hash of the server's certificate, or
/// `None` if its signature has no hash that is defined for this.
pub(crate) fn server_end_point(certificate: &[u8]) -> Option<Vec<u8>> {
    let (body, _) = read_der(certificate, SEQUENCE)?;
    let (_, rest) = read_der(body, SEQUENCE)?;
    let (algorithm, _) = read_der(rest, SEQUENCE)?;
    let (id, _) = read_der(algorithm, OBJECT_ID)?;
    const PKCS1: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01];
    const ECDSA_SHA1: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x01];
    const ECDSA_SHA2: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03];
    enum Hash {
        Sha256,
        Sha384,
        Sha512,
    }
    // MD5 and SHA-1 are replaced by SHA-256.
    let hash = match id.split_last()? {
        _ if id == ECDSA_SHA1 => Hash::Sha256,
        (4 | 5 | 11, PKCS1) | (2, ECDSA_SHA2) => Hash::Sha256,
        (12, PKCS1) | (3, ECDSA_SHA2) => Hash::Sha384,
        (13, PKCS1) | (4, ECDSA_SHA2) => Hash::Sha512,
        _ => return None,
    };
    Some(match hash {
        Hash::Sha256 => Sha256::digest(certificate).to_vec(),
        Hash::Sha384 => Sha384::digest(certificate).to_vec(),
        Hash::Sha512 => Sha512::digest(certificate).to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_hash_of_the_signature() {
        let certificate = |algorithm: &'static rcgen::SignatureAlgorithm| {
            let key = rcgen::KeyPair::generate_for(algorithm).unwrap();
            rcgen::CertificateParams::new(["db".to_owned()]).unwrap().self_signed(&key).unwrap().der().to_vec()
        };
        let length = |algorithm| server_end_point(&certificate(algorithm)).map(|hash| hash.len());
        assert_eq!(length(&rcgen::PKCS_ECDSA_P256_SHA256), Some(32));
        assert_eq!(length(&rcgen::PKCS_ECDSA_P384_SHA384), Some(48));
        assert_eq!(length(&rcgen::PKCS_ED25519), None);
        let der = certificate(&rcgen::PKCS_ECDSA_P256_SHA256);
        for end in 0..der.len() {
            assert_eq!(server_end_point(&der[..end]), None);
        }
    }
}
