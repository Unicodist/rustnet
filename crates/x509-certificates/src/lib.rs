//! # rustnet-x509-certificates
//!
//! `System.Security.Cryptography.X509Certificates` for Rust: the
//! certificates servers and clients identify themselves with, loaded from
//! the files .NET loads them from.
//!
//! ```no_run
//! use rustnet_x509_certificates::{X509Certificate2, X509CertificateLoader};
//!
//! let pem = X509Certificate2::create_from_pem_file("fullchain.pem", Some("privkey.pem"))?;
//! let pfx = X509CertificateLoader::load_pkcs12_from_file("site.pfx", Some("password"))?;
//! println!("{} expires {}", pem.subject(), pem.not_after());
//! assert!(pfx.has_private_key());
//! # Ok::<(), rustnet_system::Exception>(())
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `X509Certificate2.CreateFromPem(File)` | [`X509Certificate2::create_from_pem`], [`X509Certificate2::create_from_pem_file`] |
//! | `X509Certificate2.CreateFromEncryptedPem(File)` | [`X509Certificate2::create_from_encrypted_pem`], [`X509Certificate2::create_from_encrypted_pem_file`] |
//! | `X509CertificateLoader.LoadCertificate(FromFile)` | [`X509CertificateLoader::load_certificate`], [`X509CertificateLoader::load_certificate_from_file`] |
//! | `X509CertificateLoader.LoadPkcs12(FromFile)` | [`X509CertificateLoader::load_pkcs12`], [`X509CertificateLoader::load_pkcs12_from_file`] |
//!
//! ## Differences from .NET
//!
//! - A certificate keeps the intermediate certificates that were in the same
//!   file, as [`chain`](X509Certificate2::chain). .NET looks for them in the
//!   machine's certificate stores, which rustnet doesn't read.
//! - Whether a private key belongs to its certificate is checked when the
//!   certificate is used, not when it is loaded.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod certificate;
mod loader;
mod name;
mod pkcs12;

pub use certificate::X509Certificate2;
pub use loader::X509CertificateLoader;
/// The DER types of [`X509Certificate2::chain`] and
/// [`X509Certificate2::private_key`], which rustls uses too.
pub use rustls_pki_types as pki_types;
