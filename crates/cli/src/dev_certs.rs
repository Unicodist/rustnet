//! `rustnet dev-certs https`: the certificate for `https://localhost`.
//!
//! It lives in `localhost.pem` in rustnet's data folder, where the web
//! server looks for it (`crates/aspnetcore/kestrel/src/development_certificate.rs`:
//! keep both the same), with a copy without the key in `localhost.crt`.

use std::fs;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use clap::{Args, Subcommand};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{DerSignature, SigningKey};
use p256::elliptic_curve::rand_core::{OsRng, RngCore};
use p256::pkcs8::{EncodePrivateKey, LineEnding};
use rcgen::{
    CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa, KeyIdMethod, KeyPair, KeyUsagePurpose,
    RemoteKeyPair, SanType, SerialNumber, SignatureAlgorithm,
};
use time::{Duration, OffsetDateTime};
use x509_parser::pem::parse_x509_pem;

use crate::error::{CliError, CliResult};
use crate::toolchain::{find_on_path, home_dir, user_data_dir};

/// `ErrorNoValidCertificateFound`
const NO_VALID_CERTIFICATE: i32 = 6;
/// `ErrorCertificateNotTrusted`
const NOT_TRUSTED: i32 = 7;
/// Of the certificate in the browsers' database on Linux.
const NICKNAME: &str = "rustnet-dev-localhost";
const DAYS: i64 = 365;

#[derive(Debug, Subcommand)]
pub enum DevCertsCommand {
    /// Create the HTTPS development certificate, unless there is a valid one.
    Https(HttpsArgs),
}

#[derive(Debug, Args)]
pub struct HttpsArgs {
    /// Trust the certificate on this machine, for this user.
    #[arg(short, long)]
    trust: bool,

    /// Only check for a valid certificate (and with --trust, whether it is trusted). Exits with 6 when there is
    /// none and 7 when it isn't trusted.
    #[arg(short, long, conflicts_with_all = ["clean", "export_path"])]
    check: bool,

    /// Delete the certificate and stop trusting it.
    #[arg(long, conflicts_with_all = ["trust", "export_path"])]
    clean: bool,

    /// Also write the certificate to this PEM file.
    #[arg(long, value_name = "PATH")]
    export_path: Option<PathBuf>,

    /// With --export-path, also write the private key, unprotected, to the same path with the extension .key.
    #[arg(long, requires = "export_path")]
    no_password: bool,

    /// Print only warnings and errors.
    #[arg(short, long)]
    quiet: bool,
}

pub fn https(args: &HttpsArgs) -> CliResult {
    let say = |message: &str| {
        if !args.quiet {
            println!("{message}");
        }
    };
    let store = Store::new()?;
    if args.clean {
        let _ = store.restore_copy(); // It is deleted next.
        store.untrust();
        store.delete()?;
        say("HTTPS development certificates successfully removed from the machine.");
        return Ok(0);
    }
    if !args.check {
        store.restore_copy()?;
    }
    let existing = store.valid();
    if args.check {
        return match existing {
            None => Err(CliError::new("No valid certificate found.").with_code(NO_VALID_CERTIFICATE)),
            Some(_) if args.trust && !store.is_trusted() => Err(CliError::new(
                "The certificate is valid, but it is not trusted. Run 'rustnet dev-certs https --trust'.",
            )
            .with_code(NOT_TRUSTED)),
            Some(_) => {
                say("A valid certificate was found.");
                Ok(0)
            }
        };
    }
    if existing.is_some() {
        say("A valid HTTPS certificate is already present.");
    } else {
        // Nothing should go on trusting a replaced certificate.
        store.untrust();
        store.create()?;
        say("The HTTPS developer certificate was generated successfully.");
    }
    if let Some(path) = &args.export_path {
        store.export(path, args.no_password)?;
        say(&format!("The certificate was exported to {}.", path.display()));
    }
    if args.trust {
        if store.is_trusted() {
            say("The certificate is already trusted.");
        } else {
            store.trust(&say)?;
        }
    }
    Ok(0)
}

struct Store {
    folder: PathBuf,
}

/// A P-256 key for rcgen to sign with.
struct Key {
    key: SigningKey,
    public: Vec<u8>,
}

impl RemoteKeyPair for Key {
    fn public_key(&self) -> &[u8] {
        &self.public
    }

    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, rcgen::Error> {
        let signature: DerSignature = self.key.sign(message);
        Ok(signature.as_bytes().to_vec())
    }

    fn algorithm(&self) -> &'static SignatureAlgorithm {
        &rcgen::PKCS_ECDSA_P256_SHA256
    }
}

/// A new certificate and its key, in PEM.
fn generate(now: OffsetDateTime) -> Result<(String, String), Box<dyn std::error::Error>> {
    let key = SigningKey::random(&mut OsRng);
    let key_pem = key.to_pkcs8_pem(LineEnding::LF)?.to_string();
    let public = key.verifying_key().to_encoded_point(false).as_bytes().to_vec();
    let key_pair = KeyPair::from_remote(Box::new(Key { key, public }))?;

    let mut random = [0; 36];
    OsRng.fill_bytes(&mut random);
    let (serial, key_id) = random.split_at_mut(16);
    serial[0] = serial[0] & 0x7f | 0x40; // positive, and never shorter

    let mut name = DistinguishedName::new();
    name.push(DnType::CommonName, "localhost");
    let mut parameters = CertificateParams::default();
    parameters.distinguished_name = name;
    // Clocks of virtual machines and containers can be behind.
    parameters.not_before = now - Duration::DAY;
    parameters.not_after = now + Duration::days(DAYS);
    parameters.serial_number = Some(SerialNumber::from_slice(serial));
    parameters.key_identifier_method = KeyIdMethod::PreSpecified(key_id.to_vec());
    parameters.is_ca = IsCa::ExplicitNoCa;
    parameters.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    parameters.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    // The same names as .NET's.
    for name in ["localhost", "*.dev.localhost", "*.dev.internal", "host.docker.internal", "host.containers.internal"] {
        parameters.subject_alt_names.push(SanType::DnsName(name.try_into()?));
    }
    for address in [IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V6(Ipv6Addr::LOCALHOST)] {
        parameters.subject_alt_names.push(SanType::IpAddress(address));
    }
    Ok((parameters.self_signed(&key_pair)?.pem(), key_pem))
}

impl Store {
    fn new() -> CliResult<Self> {
        let folder = match std::env::var_os("RUSTNET_DEV_CERTS_DIR").filter(|folder| !folder.is_empty()) {
            Some(folder) => PathBuf::from(folder),
            None => user_data_dir()
                .ok_or_else(|| CliError::new("could not find your home folder to keep the certificate in"))?
                .join("rustnet")
                .join("dev-certs"),
        };
        Ok(Self { folder })
    }

    /// The certificate and its private key.
    fn pem(&self) -> PathBuf {
        self.folder.join("localhost.pem")
    }

    /// The certificate alone, for other programs.
    fn crt(&self) -> PathBuf {
        self.folder.join("localhost.crt")
    }

    /// Linux: certificates in the form OpenSSL looks for.
    fn trust_folder(&self) -> PathBuf {
        self.folder.join("trust")
    }

    /// The serial number of the certificate, if it hasn't expired.
    fn valid(&self) -> Option<String> {
        let text = fs::read(self.pem()).ok()?;
        text.windows(18).any(|window| window == b"BEGIN PRIVATE KEY-").then_some(())?;
        let (_, pem) = parse_x509_pem(&text).ok()?;
        let certificate = pem.parse_x509().ok().filter(|_| pem.label == "CERTIFICATE")?;
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let validity = certificate.validity();
        (validity.not_before.timestamp()..=validity.not_after.timestamp())
            .contains(&now)
            .then(|| certificate.raw_serial().iter().map(|byte| format!("{byte:02x}")).collect())
    }

    fn create(&self) -> CliResult<()> {
        let (certificate, key) = generate(OffsetDateTime::now_utc())
            .map_err(|e| CliError::new(format!("could not create the certificate: {e}")))?;
        fs::create_dir_all(&self.folder)
            .map_err(|e| CliError::io(format_args!("create {}", self.folder.display()), &e))?;
        // The copy can be made again from the other.
        write(&self.crt(), &certificate, false)?;
        write(&self.pem(), &format!("{certificate}{key}"), true)
    }

    fn delete(&self) -> CliResult<()> {
        for path in [self.pem(), self.crt()] {
            match fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(CliError::io(format_args!("delete {}", path.display()), &e));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn export(&self, path: &Path, with_key: bool) -> CliResult<()> {
        let text = fs::read_to_string(self.pem()).map_err(|e| CliError::io("read the certificate", &e))?;
        let (certificate, key) = text
            .find("-----BEGIN PRIVATE KEY-----")
            .map(|start| text.split_at(start))
            .ok_or_else(|| CliError::new("the certificate file has no private key"))?;
        let key_path = path.with_extension("key");
        if with_key && key_path == path {
            return Err(CliError::new("the private key goes to the .key file: export the certificate to another name"));
        }
        if let Some(folder) = path.parent().filter(|folder| !folder.as_os_str().is_empty()) {
            fs::create_dir_all(folder).map_err(|e| CliError::io(format_args!("create {}", folder.display()), &e))?;
        }
        write(path, certificate, false)?;
        if with_key { write(&key_path, key, true) } else { Ok(()) }
    }

    /// `localhost.crt` as it should be, if there is a certificate.
    fn copy(&self) -> Option<String> {
        let text = fs::read_to_string(self.pem()).ok()?;
        text.find("-----BEGIN PRIVATE KEY-----").map(|start| text[..start].to_owned())
    }

    /// Everything about trust goes by the copy.
    fn restore_copy(&self) -> CliResult<()> {
        match self.copy() {
            Some(copy) if fs::read_to_string(self.crt()).ok().as_ref() != Some(&copy) => {
                write(&self.crt(), &copy, false)
            }
            _ => Ok(()),
        }
    }

    fn is_trusted(&self) -> bool {
        let crt = self.crt();
        if fs::read_to_string(&crt).ok() != self.copy() {
            return false;
        }
        if cfg!(windows) {
            let Some(serial) = self.valid() else { return false };
            quietly(Command::new(windows_certutil()).args(["-user", "-verifystore", "Root", &serial]))
        } else if cfg!(target_os = "macos") {
            quietly(Command::new("security").args(["verify-cert", "-p", "ssl", "-c"]).arg(&crt))
        } else {
            let trusted = fs::read(self.trust_folder().join("localhost.pem"));
            trusted.is_ok_and(|trusted| fs::read(&crt).is_ok_and(|crt| crt == trusted))
        }
    }

    fn trust(&self, say: &dyn Fn(&str)) -> CliResult<()> {
        let crt = self.crt();
        let failed =
            |what: &str| CliError::new(format!("could not trust the certificate: {what}")).with_code(NOT_TRUSTED);
        if cfg!(windows) {
            say("Trusting the HTTPS development certificate. Windows asks you to confirm it the first time.");
            if !quietly(Command::new(windows_certutil()).args(["-user", "-addstore", "-f", "Root"]).arg(&crt)) {
                return Err(failed("certutil failed, or it was not confirmed"));
            }
        } else if cfg!(target_os = "macos") {
            say("Trusting the HTTPS development certificate. macOS may ask for your password.");
            let keychain = home_dir().unwrap_or_default().join("Library/Keychains/login.keychain-db");
            let mut security = Command::new("security");
            security.args(["add-trusted-cert", "-p", "basic", "-p", "ssl", "-k"]).arg(keychain).arg(&crt);
            if !security.status().is_ok_and(|status| status.success()) {
                return Err(failed("the security tool failed, or it was not confirmed"));
            }
        } else {
            return self.trust_on_linux(say, &failed);
        }
        say("Successfully trusted the existing HTTPS certificate.");
        Ok(())
    }

    /// There is no per-user store that every program reads. OpenSSL reads
    /// the folders in `SSL_CERT_DIR`, and Chromium a database.
    fn trust_on_linux(&self, say: &dyn Fn(&str), failed: &dyn Fn(&str) -> CliError) -> CliResult<()> {
        let crt = self.crt();
        let output = Command::new("openssl").args(["x509", "-noout", "-subject_hash", "-in"]).arg(&crt).output();
        let hash = match output {
            Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout).trim().to_owned(),
            Ok(output) => return Err(failed(String::from_utf8_lossy(&output.stderr).trim())),
            Err(_) => return Err(failed("the openssl command is not installed")),
        };
        let certificate = fs::read_to_string(&crt).map_err(|e| CliError::io("read the certificate", &e))?;
        let folder = self.trust_folder();
        fs::create_dir_all(&folder).map_err(|e| CliError::io(format_args!("create {}", folder.display()), &e))?;
        write(&folder.join(format!("{hash}.0")), &certificate, false)?;
        // Last: this one says that it is trusted.
        write(&folder.join("localhost.pem"), &certificate, false)?;

        if let Some((certutil, database)) = browser_database() {
            let mut add = Command::new(certutil);
            add.args(["-d", &database, "-A", "-t", "P,,", "-n", NICKNAME, "-i"]).arg(&crt);
            if quietly(&mut add) {
                say("Chromium-based browsers trust the certificate after a restart.");
            } else {
                eprintln!("warning: could not add the certificate to the browsers' database ({database})");
            }
        } else {
            say("To trust it in Chromium-based browsers too, install certutil (package libnss3-tools or nss-tools) \
                 and run this again after 'rustnet dev-certs https --clean'.");
        }
        let folder = folder.display().to_string();
        let current = std::env::var("SSL_CERT_DIR").unwrap_or_default();
        if !current.split(':').any(|entry| entry == folder) {
            let rest = if current.is_empty() { "/etc/ssl/certs" } else { "$SSL_CERT_DIR" };
            say(&format!(
                "For curl, OpenSSL and rustnet apps to trust it, set this in your shell's profile:\n  \
                 export SSL_CERT_DIR=\"{folder}:{rest}\""
            ));
        }
        Ok(())
    }

    /// Best effort: the certificate may never have been trusted.
    fn untrust(&self) {
        let crt = self.crt();
        if cfg!(windows) {
            // By serial number, so that nothing else can match.
            let serial = fs::read(&crt).ok().and_then(|text| {
                let (_, pem) = parse_x509_pem(&text).ok()?;
                let certificate = pem.parse_x509().ok()?;
                Some(certificate.raw_serial().iter().map(|byte| format!("{byte:02x}")).collect::<String>())
            });
            let Some(serial) = serial else { return };
            let store = |verb| {
                let mut command = Command::new(windows_certutil());
                command.args(["-user", verb, "Root", &serial]);
                command
            };
            if quietly(&mut store("-verifystore")) {
                quietly(&mut store("-delstore"));
            }
        } else if cfg!(target_os = "macos") {
            if crt.is_file() && self.is_trusted() {
                quietly(Command::new("security").arg("remove-trusted-cert").arg(&crt));
            }
        } else if self.trust_folder().join("localhost.pem").is_file() {
            let _ = fs::remove_dir_all(self.trust_folder());
            if let Some((certutil, database)) = browser_database() {
                quietly(Command::new(certutil).args(["-d", &database, "-D", "-n", NICKNAME]));
            }
        }
    }
}

/// NSS's `certutil` and the user's database, if there are both.
fn browser_database() -> Option<(PathBuf, String)> {
    let database = home_dir()?.join(".pki/nssdb");
    let certutil = find_on_path("certutil")?;
    database.is_dir().then(|| (certutil, format!("sql:{}", database.display())))
}

/// Windows' own, not the NSS tool of the same name.
fn windows_certutil() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    windows.join("System32").join("certutil.exe")
}

/// Runs `command` without its output; whether it succeeded.
fn quietly(command: &mut Command) -> bool {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Writes a file in one step. Only the user can read a `private` one.
fn write(path: &Path, text: &str, private: bool) -> CliResult<()> {
    let failed = |e| CliError::io(format_args!("write {}", path.display()), &e);
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", std::process::id()));
    let temporary = PathBuf::from(temporary);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private; // The user's data folder is private on Windows.
    let result = options
        .open(&temporary)
        .and_then(|mut file| file.write_all(text.as_bytes()).and_then(|()| file.sync_all()))
        .and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use x509_parser::extensions::GeneralName;

    #[test]
    fn the_certificate_suits_browsers() {
        let now = OffsetDateTime::now_utc();
        let (certificate, key) = generate(now).unwrap();
        assert!(key.starts_with("-----BEGIN PRIVATE KEY-----\n"));
        let (_, pem) = parse_x509_pem(certificate.as_bytes()).unwrap();
        let certificate = pem.parse_x509().unwrap();
        assert_eq!(certificate.subject().to_string(), "CN=localhost");
        assert_eq!(certificate.subject(), certificate.issuer());
        assert!(!certificate.is_ca());
        assert!(certificate.extended_key_usage().unwrap().unwrap().value.server_auth);
        let days = (certificate.validity().not_after.timestamp() - now.unix_timestamp()) / 86400;
        assert!((364..=365).contains(&days), "{days}");
        let names = &certificate.subject_alternative_name().unwrap().unwrap().value.general_names;
        assert!(names.contains(&GeneralName::DNSName("localhost")), "{names:?}");
        assert!(names.contains(&GeneralName::IPAddress(&[127, 0, 0, 1])), "{names:?}");
        assert_ne!(generate(now).unwrap().1, key);
    }
}
