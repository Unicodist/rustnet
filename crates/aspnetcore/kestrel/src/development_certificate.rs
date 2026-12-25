//! The development certificate that `rustnet dev-certs https` makes.

use rustnet_extensions_logging_abstractions::{ILogger, log_debug};
use rustnet_system::{Environment, Exception, Result, SpecialFolder};
use rustnet_x509_certificates::X509Certificate2;
use std::path::PathBuf;

/// Overrides the folder of the certificate.
const FOLDER_VARIABLE: &str = "RUSTNET_DEV_CERTS_DIR";

/// `localhost.pem`: the certificate and its private key. The command line
/// tool writes it (`crates/cli/src/dev_certs.rs`): keep both the same.
fn path() -> Option<PathBuf> {
    let folder = match Environment::get_environment_variable(FOLDER_VARIABLE).filter(|folder| !folder.is_empty()) {
        Some(folder) => PathBuf::from(folder),
        None => {
            let data = Environment::get_folder_path(SpecialFolder::LocalApplicationData);
            if data.is_empty() {
                return None;
            }
            PathBuf::from(data).join("rustnet").join("dev-certs")
        }
    };
    Some(folder.join("localhost.pem"))
}

/// The certificate, if there is a valid one.
pub(crate) fn find(logger: &dyn ILogger) -> Result<X509Certificate2> {
    let missing = |inner: Option<Exception>| {
        let exception = Exception::invalid_operation(
            "Unable to configure HTTPS endpoint. No server certificate was specified, and the default developer \
             certificate could not be found or is out of date.\nTo generate a developer certificate run 'rustnet \
             dev-certs https'. To trust the certificate run 'rustnet dev-certs https --trust'.",
        );
        match inner {
            Some(inner) => exception.with_inner(inner),
            None => exception,
        }
    };
    let path = path().ok_or_else(|| missing(None))?;
    let certificate =
        X509Certificate2::create_from_pem_file(&path, None::<PathBuf>).map_err(|inner| missing(Some(inner)))?;
    if !certificate.is_current() {
        return Err(missing(None));
    }
    log_debug!(
        logger,
        "Using development certificate: {certificateSubjectName} (Thumbprint: {certificateThumbprint})",
        certificate.subject(),
        certificate.thumbprint()
    );
    Ok(certificate)
}
