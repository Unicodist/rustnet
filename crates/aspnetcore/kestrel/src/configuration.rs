//! `KestrelConfigurationLoader`: the `Kestrel` configuration section.

use crate::address;
use crate::https::{CertificateFile, Https, Sni, SslProtocols};
use crate::listen::{HttpProtocols, ListenOptions};
use crate::options::KestrelServerOptions;
use rustnet_extensions_configuration_abstractions::{
    ConfigurationExtensions, IConfiguration, IConfigurationSection,
};
use rustnet_system::{Exception, ExceptionKind, Result};
use std::sync::Arc;

/// `ConfigurationReader`
pub(crate) struct ConfigurationReader(Arc<dyn IConfiguration>);

/// The settings `EndpointDefaults`, endpoints and `Sni` entries share.
#[derive(Default)]
pub(crate) struct EndpointSettings {
    pub protocols: Option<HttpProtocols>,
    pub ssl_protocols: Option<SslProtocols>,
    certificate: Option<CertificateFile>,
}

impl ConfigurationReader {
    pub fn new(section: Arc<dyn IConfiguration>) -> Self {
        Self(section)
    }

    /// `EndpointDefaults`
    pub fn endpoint_defaults(&self) -> Result<EndpointSettings> {
        settings(&*self.0.get_section("EndpointDefaults"))
    }

    /// `Certificates:Default`
    pub fn default_certificate(&self) -> Result<Option<CertificateFile>> {
        certificate(&*self.0.get_section("Certificates:Default"))
    }

    /// `Endpoints`, with the defaults of `options` applied.
    pub fn endpoints(&self, options: &KestrelServerOptions) -> Result<Vec<ListenOptions>> {
        self.0.get_section("Endpoints").get_children().iter().map(|section| endpoint(&**section, options)).collect()
    }
}

fn endpoint(section: &dyn IConfigurationSection, options: &KestrelServerOptions) -> Result<ListenOptions> {
    let name = section.key();
    let url = section.get("Url").filter(|url| !url.is_empty()).ok_or_else(|| {
        Exception::invalid_operation(format!("The endpoint {name} is missing the required 'Url' parameter."))
    })?;
    let (address, is_https) = address::parse(&url)?;
    let EndpointSettings { protocols, ssl_protocols, certificate } = settings(section)?;
    let sni = section.get_section("Sni").get_children();
    let mut listen = options.listen_options(address);
    listen.protocols = protocols.unwrap_or(listen.protocols);
    if !is_https {
        let https_only = [
            ("Certificate", certificate.is_some()),
            ("SslProtocols", ssl_protocols.is_some()),
            ("Sni", !sni.is_empty()),
        ];
        let keys: Vec<&str> = https_only.iter().filter(|(_, set)| *set).map(|(key, _)| *key).collect();
        if !keys.is_empty() {
            return Err(Exception::invalid_operation(format!(
                "The non-HTTPS endpoint {name} includes HTTPS-only configuration for {}.",
                keys.join(", ")
            )));
        }
        return Ok(listen);
    }
    // `configure_endpoint_defaults` may have turned HTTPS on already.
    if listen.https.is_none() {
        listen.use_https();
    }
    if let Some(https) = &mut listen.https {
        apply(https, ssl_protocols, certificate);
        let base = Https { sni: Vec::new(), ..https.clone() };
        for section in sni {
            let host = section.key().to_owned();
            let wildcard = host.strip_prefix('*');
            if wildcard.is_some_and(|rest| !rest.is_empty() && !rest.starts_with('.')) {
                return Err(Exception::invalid_operation(format!(
                    "The endpoint {name} has the invalid SNI host name '{host}'. A wildcard is '*' or starts with '*.'."
                )));
            }
            let EndpointSettings { protocols, ssl_protocols, certificate } = settings(&*section)?;
            let mut https = base.clone();
            apply(&mut https, ssl_protocols, certificate);
            // Kept by the listener once it has built each one.
            listen_sni(&mut listen.https, Sni { host, protocols, https });
        }
    }
    Ok(listen)
}

fn listen_sni(https: &mut Option<Https>, sni: Sni) {
    if let Some(https) = https {
        https.sni.push(sni);
    }
}

fn apply(https: &mut Https, ssl_protocols: Option<SslProtocols>, certificate: Option<CertificateFile>) {
    if let Some(protocols) = ssl_protocols {
        https.options.ssl_protocols = protocols;
    }
    if certificate.is_some() {
        https.file = certificate;
        https.options.server_certificate = None;
        https.options.server_certificate_selector = None;
    }
}

fn settings(section: &dyn IConfigurationSection) -> Result<EndpointSettings> {
    let text = |key: &str| section.get(key).filter(|value| !value.is_empty());
    if let Some(mode) = text("ClientCertificateMode").filter(|mode| !mode.eq_ignore_ascii_case("NoCertificate")) {
        // Ignoring it would let in clients that should be refused.
        return Err(not_supported(format!(
            "'{}:ClientCertificateMode' is '{mode}', but client certificates are not supported yet.",
            section.path()
        )));
    }
    Ok(EndpointSettings {
        protocols: text("Protocols").map(|value| protocols(section, &value)).transpose()?,
        ssl_protocols: ssl_protocols(section)?,
        certificate: certificate(&*section.get_section("Certificate"))?,
    })
}

fn not_supported(message: String) -> Exception {
    Exception::of_kind(ExceptionKind::NotSupportedException, message)
}

/// `None` and `Http1AndHttp2AndHttp3` are read like .NET on a machine
/// without QUIC does.
fn protocols(section: &dyn IConfigurationSection, value: &str) -> Result<HttpProtocols> {
    let mut protocols = HttpProtocols::NONE;
    for name in value.split(',') {
        protocols |= match name.trim().to_ascii_lowercase().as_str() {
            "none" => HttpProtocols::NONE,
            "http1" => HttpProtocols::HTTP1,
            "http2" => HttpProtocols::HTTP2,
            "http1andhttp2" | "http1andhttp2andhttp3" => HttpProtocols::HTTP1_AND_HTTP2,
            "http3" => return Err(not_supported(format!("'{}:Protocols': HTTP/3 is not supported.", section.path()))),
            _ => {
                return Err(Exception::invalid_operation(format!(
                    "'{}:Protocols' has the unknown value '{value}'. Use Http1, Http2 or Http1AndHttp2.",
                    section.path()
                )));
            }
        };
    }
    Ok(protocols)
}

/// `SslProtocols`: a list, or one value.
fn ssl_protocols(section: &dyn IConfigurationSection) -> Result<Option<SslProtocols>> {
    let section = section.get_section("SslProtocols");
    let single = section.value().filter(|value| !value.is_empty());
    let mut names: Vec<String> = section.get_children().iter().filter_map(|child| child.value()).collect();
    names.extend(single.iter().flat_map(|value| value.split(',')).map(str::to_owned));
    if names.is_empty() {
        return Ok(None);
    }
    let mut protocols = SslProtocols::NONE;
    for name in names {
        protocols |= match name.trim().to_ascii_lowercase().as_str() {
            "none" => SslProtocols::NONE,
            "tls12" => SslProtocols::TLS12,
            "tls13" => SslProtocols::TLS13,
            _ => {
                return Err(not_supported(format!(
                    "'{}' has the value '{name}'. Only Tls12 and Tls13 are supported.",
                    section.path()
                )));
            }
        };
    }
    Ok(Some(protocols))
}

/// `CertificateConfig`
fn certificate(section: &dyn IConfigurationSection) -> Result<Option<CertificateFile>> {
    if !section.exists() {
        return Ok(None);
    }
    let text = |key: &str| section.get(key).filter(|value| !value.is_empty());
    if text("Subject").is_some() {
        return Err(not_supported(format!(
            "'{}' names a certificate by its Subject. Certificate stores are not supported: use Path (and KeyPath).",
            section.path()
        )));
    }
    match text("Path") {
        Some(path) => Ok(Some(CertificateFile {
            path: path.into(),
            key_path: text("KeyPath").map(Into::into),
            password: section.get("Password"),
        })),
        None => Ok(None),
    }
}
