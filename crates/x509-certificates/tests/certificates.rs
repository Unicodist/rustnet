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
    assert_eq!(chain(&certificate), ["CN=Test Intermediate", "CN=Test Root"]);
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

fn chain(certificate: &X509Certificate2) -> Vec<String> {
    let subject = |der: &[u8]| X509CertificateLoader::load_certificate(der).unwrap().subject().to_owned();
    certificate.chain().iter().map(|der| subject(der)).collect()
}

/// Two authorities that signed each other have no root.
#[test]
fn pfx_with_a_circle_of_issuers() {
    let data = include_bytes!("data/cross-signed.pfx");
    let certificate = X509CertificateLoader::load_pkcs12(data, Some("password")).unwrap();
    assert_eq!(certificate.subject(), "CN=leaf");
    assert_eq!(chain(&certificate), ["CN=A", "CN=B"]);
}

#[test]
fn pfx_without_a_key() {
    let data = include_bytes!("data/certificate-only.pfx");
    let certificate = X509CertificateLoader::load_pkcs12(data, Some("password")).unwrap();
    assert_eq!(certificate.subject(), "CN=A");
    assert!(!certificate.has_private_key());
}

/// Keys that don't say which certificate is theirs, in files without
/// encryption.
#[test]
fn pfx_keys_are_matched_by_public_key() {
    const LOCAL_KEY_ID: &[u8] = &[6, 9, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 9, 21];
    let files =
        [(&include_bytes!("data/plain-rsa.pfx")[..], "CN=rsa"), (include_bytes!("data/plain-ec.pfx"), "CN=leaf")];
    for (data, subject) in files {
        let load = |data: &[u8]| {
            let certificate = X509CertificateLoader::load_pkcs12(data, None).unwrap();
            assert_eq!(certificate.subject(), subject);
            assert_eq!(chain(&certificate), ["CN=A"]);
            certificate.private_key().unwrap().secret_der().to_vec()
        };
        let key = load(data);
        let mut data = data.to_vec();
        let ids: Vec<_> = (0..data.len()).filter(|i| data[*i..].starts_with(LOCAL_KEY_ID)).collect();
        assert_eq!(ids.len(), 2);
        // Now they are attributes nobody knows.
        ids.iter().for_each(|i| data[i + LOCAL_KEY_ID.len() - 1] = 99);
        assert_eq!(load(&data), key);
    }
}

#[test]
fn pfx_limits() {
    let error = X509CertificateLoader::load_pkcs12(include_bytes!("data/slow.pfx"), Some("password")).unwrap_err();
    assert!(error.message().contains("IterationLimit"), "{error}");
}

/// Files can come from anyone: no damage may panic or hang.
#[test]
fn damaged_pfx() {
    let files = [&include_bytes!("data/plain-ec.pfx")[..], include_bytes!("data/triple-des.pfx")];
    for data in files {
        for i in 0..data.len() {
            for value in [0, 1, 0x7F, 0x80, 0xFF, data[i] ^ 0x20] {
                let mut data = data.to_vec();
                data[i] = value;
                let _ = X509CertificateLoader::load_pkcs12(&data, None);
            }
            let _ = X509CertificateLoader::load_pkcs12(&data[..i], None);
        }
    }
    // A Triple DES initialization vector of 4 bytes.
    let data = include_bytes!("data/triple-des.pfx");
    assert!(X509CertificateLoader::load_pkcs12(data, None).unwrap().has_private_key());
    let short_iv = der(0x30, &[&der(0x06, &[&[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 3, 7]]), &der(4, &[&[0; 4]])]);
    let pbkdf2 = der(0x30, &[&der(4, &[&[0; 8]]), &der(2, &[&[1]])]);
    let pbkdf2 = der(0x30, &[&der(0x06, &[&[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 5, 12]]), &pbkdf2]);
    let pbes2 = der(0x06, &[&[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 5, 13]]);
    let algorithm = der(0x30, &[&pbes2, &der(0x30, &[&pbkdf2, &short_iv])]);
    let key = der(0x30, &[&algorithm, &der(4, &[&[0; 8]])]);
    let bag = der(0x30, &[&der(0x06, &[&[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 12, 10, 1, 2]]), &der(0xA0, &[&key])]);
    let error = X509CertificateLoader::load_pkcs12(&pfx(&bag), None).unwrap_err();
    assert!(error.message().contains("invalid"), "{error}");
}

/// The DER of `contents`, which are up to 65535 bytes, with this tag.
fn der(tag: u8, contents: &[&[u8]]) -> Vec<u8> {
    let contents = contents.concat();
    let [high, low] = u16::try_from(contents.len()).unwrap().to_be_bytes();
    let mut der = match (high, low) {
        (0, 0..=0x7F) => vec![tag, low],
        (0, _) => vec![tag, 0x81, low],
        _ => vec![tag, 0x82, high, low],
    };
    der.extend(contents);
    der
}

/// A PKCS#12 file with one bag, without encryption.
fn pfx(bag: &[u8]) -> Vec<u8> {
    let data = |contents: &[u8]| {
        let oid = der(6, &[&[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 7, 1]]);
        der(0x30, &[&oid, &der(0xA0, &[&der(4, &[contents])])])
    };
    let safe = der(0x30, &[&data(&der(0x30, &[bag]))]);
    der(0x30, &[&[2, 1, 3], &data(&safe)])
}

#[test]
fn nested_pfx_bags() {
    let oid = |last: u8| der(6, &[&[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 12, 10, 1, last]]);
    let x509 = der(6, &[&[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 9, 22, 1]]);
    let certificate = X509CertificateLoader::load_pkcs12(CHAIN_PFX, Some("password")).unwrap();
    let value = der(0x30, &[&x509, &der(0xA0, &[&der(4, &[certificate.raw_data()])])]);
    let mut bag = der(0x30, &[&oid(3), &der(0xA0, &[&value])]);
    let mut results = Vec::new();
    for _ in 0..=11 {
        results.push(X509CertificateLoader::load_pkcs12(&pfx(&bag), None).is_ok_and(|loaded| loaded == certificate));
        bag = der(0x30, &[&oid(6), &der(0xA0, &[&der(0x30, &[&bag])])]);
    }
    assert_eq!(results, [[true; 11].as_slice(), &[false]].concat());
}

/// The same name as `PrintableString` and as `UTF8String`.
#[test]
fn issuers_are_found_by_name_and_not_encoding() {
    use rcgen::{BasicConstraints, DnValue, IsCa};
    let ca_key = KeyPair::generate().unwrap();
    let ca = |name: DnValue| {
        let mut parameters = CertificateParams::default();
        parameters.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        parameters.distinguished_name = rcgen::DistinguishedName::new();
        parameters.distinguished_name.push(DnType::CommonName, name);
        parameters.self_signed(&ca_key).unwrap()
    };
    let (printable, utf8) = (ca(DnValue::PrintableString("Some CA".try_into().unwrap())), ca("Some CA".into()));
    let leaf = CertificateParams::new(["a.test".to_owned()])
        .unwrap()
        .signed_by(&KeyPair::generate().unwrap(), &printable, &ca_key)
        .unwrap();
    let oid = der(6, &[&[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 12, 10, 1, 3]]);
    let x509 = der(6, &[&[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 9, 22, 1]]);
    let bag = |certificate: &[u8]| {
        let value = der(0x30, &[&x509, &der(0xA0, &[&der(4, &[certificate])])]);
        der(0x30, &[&oid, &der(0xA0, &[&value])])
    };
    let data = pfx(&[bag(leaf.der()), bag(utf8.der())].concat());
    assert_eq!(chain(&X509CertificateLoader::load_pkcs12(&data, None).unwrap()), ["CN=Some CA"]);
}

#[test]
fn der_certificate_with_a_pem_key() {
    let folder = std::env::temp_dir().join(format!("rustnet-x509-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let key = KeyPair::generate().unwrap();
    let certificate = CertificateParams::new(["a.test".to_owned()]).unwrap().self_signed(&key).unwrap();
    std::fs::write(folder.join("a.cer"), certificate.der()).unwrap();
    std::fs::write(folder.join("a.key"), key.serialize_pem()).unwrap();
    let loaded = X509Certificate2::create_from_pem_file(folder.join("a.cer"), Some(folder.join("a.key")));
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(loaded.unwrap().has_private_key());
}
