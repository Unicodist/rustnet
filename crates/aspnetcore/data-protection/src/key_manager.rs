//! `KeyManagementOptions` and `XmlKeyManager`.

use crate::encryptor::{Encryptor, MASTER_KEY_LENGTH, random};
use crate::key::{Element, Revoked, read, write_key, write_revocation};
use crate::{AuthenticatedEncryptorConfiguration, IXmlRepository, Key};
use rustnet_extensions_logging_abstractions::{ILogger, log_debug, log_error, log_information, log_warning};
use rustnet_system::{DateTimeOffset, Exception, Guid, Result, TimeSpan};
use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// `KeyManagementOptions`: how the key ring is managed. The methods of
/// [`DataProtectionBuilder`](crate::DataProtectionBuilder) set them too.
#[derive(Clone)]
pub struct KeyManagementOptions {
    /// `AutoGenerateKeys`: whether new keys are made when they are needed.
    /// True by default. Turn it off on servers that must only use the keys
    /// another one makes.
    pub auto_generate_keys: bool,
    /// `NewKeyLifetime`: 90 days by default, and at least a week.
    pub new_key_lifetime: TimeSpan,
    /// `AuthenticatedEncryptorConfiguration`: the algorithms of new keys.
    pub authenticated_encryptor_configuration: AuthenticatedEncryptorConfiguration,
    /// `XmlRepository`: where keys are kept. By default a directory of the
    /// user: see the [crate's documentation](crate#where-keys-are-kept).
    pub xml_repository: Option<Arc<dyn IXmlRepository>>,
}

impl Default for KeyManagementOptions {
    fn default() -> Self {
        Self {
            auto_generate_keys: true,
            new_key_lifetime: TimeSpan::from_dhms(90, 0, 0, 0),
            authenticated_encryptor_configuration: AuthenticatedEncryptorConfiguration::default(),
            xml_repository: None,
        }
    }
}

impl KeyManagementOptions {
    pub(crate) fn check(&self) -> Result<()> {
        // Shorter ones would expire before every server has seen the next.
        if self.new_key_lifetime.total_days() < 7.0 {
            return Err(Exception::argument_out_of_range(
                "new_key_lifetime",
                "The new key lifetime must be at least one week.",
            ));
        }
        Ok(())
    }
}

impl fmt::Debug for KeyManagementOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyManagementOptions")
            .field("auto_generate_keys", &self.auto_generate_keys)
            .field("new_key_lifetime", &self.new_key_lifetime)
            .field("authenticated_encryptor_configuration", &self.authenticated_encryptor_configuration)
            .field("xml_repository", &self.xml_repository.is_some())
            .finish()
    }
}

/// The current time, which tests replace.
pub(crate) type Clock = Arc<dyn Fn() -> DateTimeOffset + Send + Sync>;

/// `XmlKeyManager`, .NET's `IKeyManager`: the keys that
/// [`IXmlRepository`] stores. A service, for tools that make or revoke keys.
/// Applications don't need it: new keys are made by themselves.
pub struct XmlKeyManager {
    repository: Arc<dyn IXmlRepository>,
    configuration: AuthenticatedEncryptorConfiguration,
    logger: Arc<dyn ILogger>,
    clock: Clock,
    /// Counts the changes this manager made.
    version: AtomicU64,
}

impl XmlKeyManager {
    pub(crate) fn new(
        repository: Arc<dyn IXmlRepository>,
        configuration: AuthenticatedEncryptorConfiguration,
        logger: Arc<dyn ILogger>,
        clock: Clock,
    ) -> Self {
        Self { repository, configuration, logger, clock, version: AtomicU64::new(0) }
    }

    pub(crate) fn version(&self) -> u64 {
        self.version.load(Ordering::SeqCst)
    }

    /// `CreateNewKey(activationDate, expirationDate)`: adds a key to the key
    /// ring.
    pub fn create_new_key(&self, activation_date: DateTimeOffset, expiration_date: DateTimeOffset) -> Result<Key> {
        if expiration_date <= activation_date {
            return Err(Exception::argument("expiration_date", "A key must expire after it is activated."));
        }
        self.create_key((self.clock)(), activation_date, expiration_date)
    }

    pub(crate) fn create_key(
        &self,
        creation_date: DateTimeOffset,
        activation_date: DateTimeOffset,
        expiration_date: DateTimeOffset,
    ) -> Result<Key> {
        let id = Guid::try_new_guid()?;
        log_information!(
            self.logger,
            event_id = 58,
            "Creating key {KeyId} with creation date {CreationDate}, activation date {ActivationDate}, and expiration \
             date {ExpirationDate}.",
            braced(&id),
            shown(creation_date),
            shown(activation_date),
            shown(expiration_date)
        );
        let master_key: [u8; MASTER_KEY_LENGTH] = random()?;
        let encryptor = Arc::new(Encryptor::new(self.configuration, &master_key)?);
        let element =
            write_key((id, creation_date, activation_date, expiration_date), self.configuration, &master_key)?;
        self.repository.store_element(&element, &format!("key-{id}"))?;
        self.version.fetch_add(1, Ordering::SeqCst);
        Ok(Key { id, creation_date, activation_date, expiration_date, revoked: false, encryptor })
    }

    /// `GetAllKeys()`: also expired and revoked ones. Keys that can't be
    /// used are left out, with an error in the log. Fails if a revocation
    /// can't be read.
    pub fn get_all_keys(&self) -> Result<Vec<Key>> {
        Ok(self.read_keys()?.0)
    }

    /// All keys, and the time before which every key is revoked.
    pub(crate) fn read_keys(&self) -> Result<(Vec<Key>, Option<DateTimeOffset>)> {
        let (mut keys, mut ids) = (Vec::<Key>::new(), HashSet::new());
        let (mut revoked_ids, mut revoked_before) = (HashSet::new(), None::<DateTimeOffset>);
        for element in self.repository.get_all_elements()? {
            match read(&element)? {
                Element::Key(key) => {
                    log_debug!(self.logger, event_id = 18, "Found key {KeyId}.", braced(&key.id));
                    if ids.insert(key.id) {
                        keys.push(key);
                    }
                }
                Element::UnusableKey { id, error } => log_error!(
                    self.logger,
                    event_id = 26,
                    exception = &error,
                    "The key {KeyId} in the key ring can't be used.",
                    format!("{{{id}}}")
                ),
                Element::Revocation(Revoked::Key(id)) => {
                    log_debug!(self.logger, event_id = 20, "Found revocation of key {KeyId}.", braced(&id));
                    revoked_ids.insert(id);
                }
                Element::Revocation(Revoked::CreatedBefore(date)) => {
                    log_debug!(
                        self.logger,
                        event_id = 19,
                        "Found revocation of all keys created prior to {RevocationDate}.",
                        shown(date)
                    );
                    revoked_before = revoked_before.max(Some(date));
                }
                Element::Unknown(name) => log_warning!(
                    self.logger,
                    event_id = 15,
                    "Unknown element with name '{Name}' found in keyring, skipping.",
                    name
                ),
            }
        }
        for key in &mut keys {
            // Not at the same time: a key made right after a revocation is good.
            key.revoked = revoked_ids.contains(&key.id) || revoked_before.is_some_and(|date| key.creation_date < date);
        }
        Ok((keys, revoked_before))
    }

    /// `RevokeKey(keyId, reason)`: from now on, everything the key
    /// protected is refused, here at once and on other servers within a day.
    /// Can't be undone.
    pub fn revoke_key(&self, key_id: Guid, reason: Option<&str>) -> Result<()> {
        let now = (self.clock)();
        log_information!(
            self.logger,
            event_id = 36,
            "Revoking key {KeyId} at {RevocationDate} for reason '{Reason}'.",
            braced(&key_id),
            shown(now),
            reason
        );
        self.store_revocation(&write_revocation(now, &Revoked::Key(key_id), reason)?, &format!("revocation-{key_id}"))
    }

    /// `RevokeAllKeys(revocationDate, reason)`: revokes every key created
    /// before `revocation_date`, for example after a break-in. With a date
    /// that is ahead, the key that replaces them is still good. If this
    /// fails, some keys may be revoked already: call it again.
    pub fn revoke_all_keys(&self, revocation_date: DateTimeOffset, reason: Option<&str>) -> Result<()> {
        let dated_ahead = self.dated_ahead(revocation_date)?;
        log_information!(
            self.logger,
            event_id = 22,
            "Revoking all keys as of {RevocationDate} for reason '{Reason}'.",
            shown(revocation_date),
            reason
        );
        let element = write_revocation(revocation_date, &Revoked::CreatedBefore(revocation_date), reason)?;
        let time = revocation_date.to_universal_time().to_string_format("yyyyMMddTHHmmssfffffffZ")?;
        self.store_revocation(&element, &format!("revocation-{time}"))?;
        // Try all, whatever happens to one.
        let results: Vec<_> = dated_ahead.into_iter().map(|id| self.revoke_key(id, reason)).collect();
        results.into_iter().collect()
    }

    /// The keys that were made before `revocation_date` although their
    /// creation date is not before it.
    fn dated_ahead(&self, revocation_date: DateTimeOffset) -> Result<Vec<Guid>> {
        let (keys, revoked_before) = self.read_keys()?;
        let now = (self.clock)();
        let is_dated_ahead = |key: &&Key| {
            // The key ring gives a key that replaces others after a
            // revocation with a date that is ahead that creation date.
            let replacement = revoked_before == Some(key.creation_date);
            !key.revoked
                && key.creation_date >= revocation_date
                && (replacement && key.activation_date < revocation_date
                    // Whatever its date says, it exists now.
                    || key.creation_date > now && revocation_date >= now)
        };
        Ok(keys.iter().filter(is_dated_ahead).map(|key| key.id).collect())
    }

    fn store_revocation(&self, element: &str, friendly_name: &str) -> Result<()> {
        self.repository.store_element(element, friendly_name)?;
        self.version.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// The formats of .NET's log messages.
pub(crate) fn braced(id: &Guid) -> String {
    format!("{{{id}}}")
}

fn shown(date: DateTimeOffset) -> String {
    date.to_string_format("u").unwrap_or_default()
}

impl fmt::Debug for XmlKeyManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("XmlKeyManager").field("configuration", &self.configuration).finish_non_exhaustive()
    }
}
