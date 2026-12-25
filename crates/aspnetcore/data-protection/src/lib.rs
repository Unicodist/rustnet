//! # rustnet-aspnetcore-data-protection
//!
//! `Microsoft.AspNetCore.DataProtection` for Rust: encrypts data that an
//! application hands out and gets back, such as a cookie or the token in a
//! link, so that nobody else can read or change it. Keys are made, stored
//! and replaced by themselves.
//!
//! ```
//! use rustnet_aspnetcore_data_protection::*;
//! use rustnet_extensions_dependency_injection::*;
//! use std::sync::Arc;
//!
//! #[derive(Injectable)]
//! struct Invitations {
//!     provider: Arc<dyn IDataProtectionProvider>,
//! }
//!
//! impl Invitations {
//!     fn token(&self, email: &str) -> rustnet_system::Result<String> {
//!         self.provider.create_protector("Shop.Invitations").protect_string(email)
//!     }
//!
//!     fn email(&self, token: &str) -> rustnet_system::Result<String> {
//!         self.provider.create_protector("Shop.Invitations").unprotect_string(token)
//!     }
//! }
//!
//! # fn main() -> rustnet_system::Result<()> {
//! let mut services = ServiceCollection::new();
//! services.add_data_protection().set_application_name("shop");
//! # services.add_data_protection().use_ephemeral_data_protection_provider();
//! services.add_singleton::<Invitations, Invitations>();
//! let services = services.build_service_provider()?;
//!
//! let invitations = services.get_required_service::<Invitations>()?;
//! let token = invitations.token("ada@example.com")?;
//! assert_eq!(invitations.email(&token)?, "ada@example.com");
//! # Ok(()) }
//! ```
//!
//! | .NET | rustnet |
//! |---|---|
//! | `services.AddDataProtection()` | [`DataProtectionServiceCollectionExtensions`] |
//! | `IDataProtectionBuilder`: `SetApplicationName`, `PersistKeysToFileSystem`, ... | [`DataProtectionBuilder`] |
//! | `IDataProtectionProvider`, `IDataProtector` | same names |
//! | `Protect(string)`, `Unprotect(string)`, `CreateProtector(purposes)` | [`DataProtectorExtensions`], [`DataProtectionProviderExtensions`] |
//! | `IPersistedDataProtector.DangerousUnprotect` | [`IDataProtector::dangerous_unprotect`] |
//! | `ToTimeLimitedDataProtector()`, `ITimeLimitedDataProtector` | [`DataProtectionAdvancedExtensions`], [`TimeLimitedDataProtector`] |
//! | `IKeyManager`, `IKey`, `KeyManagementOptions` | [`XmlKeyManager`], [`Key`], [`KeyManagementOptions`] |
//! | `IXmlRepository`, `FileSystemXmlRepository` | same names |
//! | `DataProtectionProvider.Create(...)`, `EphemeralDataProtectionProvider` | [`DataProtectionProvider`], [`EphemeralDataProtectionProvider`] |
//!
//! ## Where keys are kept
//!
//! By default in the user's local application data, in
//! `rustnet/data-protection-keys` (`~/.local/share` on Linux). Whoever can
//! read a key can read and forge everything it protects. The files are only
//! readable by the user on Unix, but not encrypted.
//!
//! Set another place with
//! [`persist_keys_to_file_system`](DataProtectionBuilder::persist_keys_to_file_system)
//! when
//!
//! - the application runs in a container: put the keys on a volume, or a new
//!   container can't read the data of the previous one;
//! - several servers run the application: they need the same keys, and the
//!   same [`set_application_name`](DataProtectionBuilder::set_application_name).
//!
//! For a database or cache, implement [`IXmlRepository`].
//!
//! A key is used for 90 days. The next one is made two days before, so that
//! every server knows it in time, and old keys stay to read old data.
//!
//! ## Sharing data with ASP.NET Core
//!
//! Payloads and key files have the format of ASP.NET Core. An application in
//! .NET and one in Rust can read each other's data if they use the same key
//! directory and application name. In the .NET application, keys must not be
//! encrypted at rest (`ProtectKeysWith...`; on Windows that is the default
//! unless `PersistKeysToFileSystem` is called), and algorithms must be from
//! `AuthenticatedEncryptorConfiguration`.
//!
//! ## Differences from .NET
//!
//! - The default key directory is a different one, because rustnet can't
//!   read keys that .NET encrypts for the Windows user.
//! - Keys can't be encrypted at rest yet (`ProtectKeysWithCertificate`,
//!   `ProtectKeysWithDpapi`), nor kept in the registry, Redis or Entity
//!   Framework Core. A key that is encrypted is left out, with an error in the
//!   log.
//! - A revoked key is refused at once in the process that revoked it. In
//!   .NET 10 a few more requests may use it.
//! - If keys can't be read again or a new one can't be stored, the
//!   application goes on with those it has.
//! - Without a home directory that can be written to, keys are only kept in
//!   memory, with a warning in the log. `DataProtectionProvider::create`,
//!   which has no log, fails instead.
//! - [`IXmlRepository`] handles XML as text: there is no `XElement`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod encryptor;
mod errors;
mod extensions;
mod key;
mod key_manager;
mod key_ring;
mod protector;
mod provider;
mod repository;
mod time_limited;

pub use encryptor::{AuthenticatedEncryptorConfiguration, EncryptionAlgorithm, ValidationAlgorithm};
pub use extensions::{
    DataProtectionBuilder, DataProtectionOptions, DataProtectionProvider, DataProtectionServiceCollectionExtensions,
    EphemeralDataProtectionProvider,
};
pub use key::Key;
pub use key_manager::{KeyManagementOptions, XmlKeyManager};
pub use provider::{
    DangerousUnprotectResult, DataProtectionProviderExtensions, DataProtectorExtensions, IDataProtectionProvider,
    IDataProtector,
};
pub use repository::{FileSystemXmlRepository, IXmlRepository};
pub use time_limited::{DataProtectionAdvancedExtensions, TimeLimitedDataProtector};
