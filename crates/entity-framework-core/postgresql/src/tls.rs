//! Encryption, and the check of the server's certificate.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{
    CryptoProvider, WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature,
    verify_tls13_signature_with_raw_key,
};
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

/// The name that the certificate must be for.
pub(crate) fn server_name(settings: &NpgsqlConnectionStringBuilder) -> Result<ServerName<'static>> {
    // An IPv6 address can have the network interface after it: `fe80::1%eth0`.
    let host = settings.host.split_once('%').map_or(settings.host.as_str(), |(address, _)| address);
    match ServerName::try_from(host.to_owned()) {
        Ok(name) => Ok(name),
        // Nobody looks at it. No name is sent for an address.
        Err(_) if settings.ssl_mode != SslMode::VerifyFull => Ok(ServerName::from(std::net::Ipv4Addr::UNSPECIFIED)),
        Err(_) => Err(Exception::argument("connection_string", format!("The host name '{host}' is invalid."))),
    }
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
        let algorithms = &self.provider.signature_verification_algorithms;
        match &self.check {
            Check::Chain { .. } => verify_tls12_signature(message, cert, dss, algorithms),
            Check::Nothing => verify_with_key(message, cert, dss, algorithms),
        }
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        match &self.check {
            Check::Chain { .. } => verify_tls13_signature(message, cert, dss, algorithms),
            Check::Nothing => {
                let key = public_key(cert).ok_or(CertificateError::BadEncoding)?;
                verify_tls13_signature_with_raw_key(message, &key.info.into(), dss, algorithms)
            }
        }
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

const INTEGER: u8 = 0x02;
const BIT_STRING: u8 = 0x03;
const OBJECT_ID: u8 = 0x06;
const SEQUENCE: u8 = 0x30;
/// `[0]`, the version of a certificate.
const VERSION: u8 = 0xA0;

/// The key of a certificate.
struct PublicKey<'a> {
    /// `SubjectPublicKeyInfo`, the whole element.
    info: &'a [u8],
    /// The content of its `AlgorithmIdentifier`.
    algorithm: &'a [u8],
    key: &'a [u8],
}

/// Takes the key out of a certificate, without looking at the rest: rustls
/// refuses certificates of version 1, which `openssl x509 -req` makes.
fn public_key(certificate: &[u8]) -> Option<PublicKey<'_>> {
    let (body, _) = read_der(certificate, SEQUENCE)?;
    let (mut rest, _) = read_der(body, SEQUENCE)?;
    if let Some((_, after)) = read_der(rest, VERSION) {
        rest = after;
    }
    // The serial number, the algorithm of the signature, the issuer, how long
    // it is valid, and the subject.
    for tag in [INTEGER, SEQUENCE, SEQUENCE, SEQUENCE, SEQUENCE] {
        (_, rest) = read_der(rest, tag)?;
    }
    let (content, after) = read_der(rest, SEQUENCE)?;
    let (algorithm, key) = read_der(content, SEQUENCE)?;
    let (key, _) = read_der(key, BIT_STRING)?;
    // The first byte counts the bits that aren't used.
    Some(PublicKey { info: &rest[..rest.len() - after.len()], algorithm, key: key.strip_prefix(&[0])? })
}

/// Like `verify_tls12_signature`, for a certificate that isn't checked. The
/// signature shows that the server has the key.
fn verify_with_key(
    message: &[u8],
    certificate: &[u8],
    signature: &DigitallySignedStruct,
    algorithms: &WebPkiSupportedAlgorithms,
) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
    let key = public_key(certificate).ok_or(CertificateError::BadEncoding)?;
    let candidates = algorithms.mapping.iter().filter(|(scheme, _)| *scheme == signature.scheme);
    let is_valid = candidates.flat_map(|(_, algorithms)| *algorithms).any(|algorithm| {
        algorithm.public_key_alg_id().as_ref() == key.algorithm
            && algorithm.verify_signature(key.key, message, signature.signature()).is_ok()
    });
    if is_valid { Ok(HandshakeSignatureValid::assertion()) } else { Err(CertificateError::BadSignature.into()) }
}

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
    use rustls::pki_types::PrivatePkcs8KeyDer;
    use rustls::server::{ClientHello, ResolvesServerCert};
    use rustls::sign::CertifiedKey;
    use rustls::{ServerConfig, version};

    use super::*;

    #[derive(Debug)]
    struct Always(Arc<CertifiedKey>);

    impl ResolvesServerCert for Always {
        fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
            Some(self.0.clone())
        }
    }

    /// Connects to a server that presents `certificate`, which has the key
    /// `certificate_key`, but signs with `key`.
    async fn handshake(
        mode: SslMode,
        certificate: &[u8],
        key: &rcgen::KeyPair,
        version: &'static rustls::SupportedProtocolVersion,
    ) -> std::io::Result<()> {
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let key = provider().key_provider.load_private_key(key).unwrap();
        let certified = CertifiedKey::new(vec![certificate.to_vec().into()], key);
        let server = ServerConfig::builder_with_provider(provider()).with_protocol_versions(&[version]).unwrap();
        let server = server.with_no_client_auth().with_cert_resolver(Arc::new(Always(certified.into())));
        let mut settings = NpgsqlConnectionStringBuilder::new();
        settings.ssl_mode = mode;
        let client = tokio_rustls::TlsConnector::from(client_config(&settings).unwrap());
        let (a, b) = tokio::io::duplex(1 << 16);
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
        let (client, _) = tokio::join!(client.connect("db".try_into().unwrap(), a), acceptor.accept(b));
        client.map(drop)
    }

    #[test]
    fn names_of_servers() {
        let name = |host: &str, mode| {
            let mut settings = NpgsqlConnectionStringBuilder::new();
            settings.host = host.into();
            settings.ssl_mode = mode;
            server_name(&settings).ok().map(|name| name.to_str().into_owned())
        };
        assert_eq!(name("db.example", SslMode::VerifyFull).unwrap(), "db.example");
        assert_eq!(name("fe80::1%eth0", SslMode::VerifyFull).unwrap(), "fe80::1");
        assert_eq!(name("db-", SslMode::VerifyCA).unwrap(), "0.0.0.0");
        assert_eq!(name("db-", SslMode::VerifyFull), None);
    }

    #[tokio::test]
    async fn certificates_of_version_1_are_not_refused_without_a_check() {
        for algorithm in [&rcgen::PKCS_ECDSA_P256_SHA256, &rcgen::PKCS_ED25519] {
            let key = rcgen::KeyPair::generate_for(algorithm).unwrap();
            let certificate = rcgen::CertificateParams::new(["db".to_owned()]).unwrap().self_signed(&key).unwrap();
            let mut old = certificate.der().to_vec();
            // `[0] { INTEGER 2 }`: version 3.
            let position = old.windows(5).position(|w| w == [0xA0, 3, 2, 1, 2]).unwrap();
            old[position + 4] = 0;
            let other = rcgen::KeyPair::generate_for(algorithm).unwrap();
            for version in [&version::TLS12, &version::TLS13] {
                for certificate in [&old, &certificate.der().to_vec()] {
                    handshake(SslMode::Prefer, certificate, &key, version).await.unwrap();
                    // Somebody who has only seen the certificate.
                    let error = handshake(SslMode::Require, certificate, &other, version).await.unwrap_err();
                    assert!(error.to_string().contains("BadSignature"), "{error}");
                }
                assert!(handshake(SslMode::VerifyCA, &old, &key, version).await.is_err());
            }
            for end in 0..old.len() {
                let _ = public_key(&old[..end]);
            }
        }
    }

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
