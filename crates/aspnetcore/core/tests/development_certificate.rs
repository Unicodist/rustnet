//! The development certificate. On its own because it changes an
//! environment variable of the process.

use rcgen::{CertificateParams, KeyPair};
use rustnet_aspnetcore::*;
use rustnet_system::{Environment, Result};

async fn start() -> Result<String> {
    let mut builder = WebApplication::create_builder();
    builder.logging().clear_providers();
    builder.web_host().use_urls(["https://127.0.0.1:0"]);
    let app = builder.build()?;
    app.start_async().await?;
    Ok(app.urls().to_vec().remove(0))
}

#[tokio::test]
async fn https_urls_use_the_development_certificate() {
    let folder = tempfile::tempdir().unwrap();
    Environment::set_environment_variable("RUSTNET_DEV_CERTS_DIR", folder.path().to_str()).unwrap();
    let missing = start().await.unwrap_err();
    assert!(missing.message().contains("rustnet dev-certs https"), "{missing}");

    let write = |year| {
        let key = KeyPair::generate().unwrap();
        let mut parameters = CertificateParams::new(["localhost".to_owned()]).unwrap();
        parameters.not_after = rcgen::date_time_ymd(year, 1, 1);
        let certificate = parameters.self_signed(&key).unwrap();
        let text = format!("{}{}", certificate.pem(), key.serialize_pem());
        std::fs::write(folder.path().join("localhost.pem"), text).unwrap();
    };
    write(2020);
    let expired = start().await.unwrap_err();
    assert!(expired.message().contains("out of date"), "{expired}");
    write(4000);
    assert!(start().await.unwrap().starts_with("https://127.0.0.1:"));
}
