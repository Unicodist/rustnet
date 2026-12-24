//! Files made by OpenSSL (`tests/data`; the keys protect nothing) and by
//! rcgen.

use rcgen::{CertificateParams, DnType, KeyPair};
use rustnet_system::{DateTime, ExceptionKind};
use rustnet_x509_certificates::pki_types::PrivateKeyDer;
use rustnet_x509_certificates::{X509Certificate2, X509CertificateLoader};

const CHAIN_PFX: &[u8] = include_bytes!("data/chain.pfx");
const LEGACY_PFX: &[u8] = include_bytes!("data/legacy-no-password.pfx");
const ENCRYPTED_PEM: &str = include_str!("data/encrypted.pem");
const SUBJECT: &str = "CN=example.test, O=\"Example, \"\"Ltd\"\"\", C=NP";

#[test]
fn pfx_with_chain() {
    let certificate = X509CertificateLoader::load_pkcs12(CHAIN_PFX, Some("password")).unwrap();
    assert_eq!(certificate.subject(), SUBJECT);
    assert_eq!(certificate.issuer(), "CN=Test Intermediate");
    assert_eq!(certificate.serial_number(), "00A1B2C3");
    assert_eq!(certificate.thumbprint(), "948AFDD7177ECF14E000E8ACCB870254BA56CCC0");
    let not_before = DateTime::new_hms(2026, 12, 24, 4, 50, 38).unwrap();
    assert_eq!(certificate.not_before().to_universal_time().ticks(), not_before.ticks());
    assert!(certificate.has_private_key() && certificate.not_after() > certificate.not_before());
    let chain: Vec<_> = certificate
        .chain()
        .iter()
        .map(|der| X509CertificateLoader::load_certificate(der).unwrap().subject().to_owned())
        .collect();
    assert_eq!(chain, ["CN=Test Intermediate", "CN=Test Root"]);
}

#[test]
fn every_format_gives_the_same_certificate_and_key() {
    let pfx = X509CertificateLoader::load_pkcs12(CHAIN_PFX, Some("password")).unwrap();
    let legacy = X509CertificateLoader::load_pkcs12(LEGACY_PFX, None).unwrap();
    let pem = X509Certificate2::create_from_encrypted_pem(ENCRYPTED_PEM, ENCRYPTED_PEM, "password").unwrap();
    assert_eq!(pfx, legacy);
    assert_eq!(pfx, pem);
    assert_eq!(pem.chain().len(), 1);
    let key = |certificate: &X509Certificate2| certificate.private_key().unwrap().secret_der().to_vec();
    assert_eq!(key(&pfx), key(&legacy));
    assert_eq!(key(&pfx), key(&pem));
    assert!(!format!("{pfx:?}").contains(&format!("{:?}", &key(&pfx)[..4])));
}

#[test]
fn files() {
    let data = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data");
    let pfx = X509CertificateLoader::load_pkcs12_from_file(format!("{data}/chain.pfx"), Some("password")).unwrap();
    let path = format!("{data}/encrypted.pem");
    let pem = X509Certificate2::create_from_encrypted_pem_file(&path, "password", None::<&str>).unwrap();
    assert_eq!(pfx, pem);
    assert!(!X509CertificateLoader::load_certificate_from_file(&path).unwrap().has_private_key());
    let missing = X509CertificateLoader::load_certificate_from_file("nowhere.cer").unwrap_err();
    assert!(missing.is(&ExceptionKind::FileNotFoundException), "{missing}");
}

#[test]
fn generated_pem() {
    let key = KeyPair::generate().unwrap();
    let mut parameters = CertificateParams::new(["a.test".to_owned()]).unwrap();
    parameters.distinguished_name.push(DnType::CommonName, "a.test");
    parameters.not_before = rcgen::date_time_ymd(2020, 1, 1);
    parameters.not_after = rcgen::date_time_ymd(2021, 1, 1);
    let certificate = parameters.self_signed(&key).unwrap();
    let loaded = X509Certificate2::create_from_pem(&certificate.pem(), &key.serialize_pem()).unwrap();
    assert!(matches!(loaded.private_key(), Some(PrivateKeyDer::Pkcs8(_))));
    assert!(!loaded.is_current(), "it expired in 2021");
    assert_eq!(X509CertificateLoader::load_certificate(certificate.der()).unwrap(), loaded);
}

#[test]
fn errors_say_what_is_wrong() {
    let fails = |result: rustnet_system::Result<X509Certificate2>, text: &str| {
        let exception = result.unwrap_err();
        assert!(exception.is(&ExceptionKind::CryptographicException), "{exception}");
        assert!(exception.message().contains(text), "{exception}");
    };
    fails(X509CertificateLoader::load_pkcs12(CHAIN_PFX, Some("wrong")), "password may be incorrect");
    fails(X509CertificateLoader::load_pkcs12(CHAIN_PFX, None), "password may be incorrect");
    fails(X509CertificateLoader::load_pkcs12(b"nonsense", None), "PKCS#12");
    fails(X509CertificateLoader::load_certificate(b"nonsense"), "not valid X.509");
    fails(X509CertificateLoader::load_certificate(b""), "not valid X.509");
    fails(X509Certificate2::create_from_pem("", ""), "private key");
    fails(X509Certificate2::create_from_pem(ENCRYPTED_PEM, ENCRYPTED_PEM), "encrypted");
    fails(X509Certificate2::create_from_encrypted_pem(ENCRYPTED_PEM, ENCRYPTED_PEM, "wrong"), "password");
    fails(X509Certificate2::create_from_encrypted_pem(ENCRYPTED_PEM, "none", "password"), "ENCRYPTED PRIVATE KEY");
}
