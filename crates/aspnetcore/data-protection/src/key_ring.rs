//! The key ring in memory: which key protects, and when to look for new ones.

use crate::Key;
use crate::encryptor::{Encryptor, random};
use crate::errors::no_default_key;
use crate::key_manager::{CLOCK_SKEW, Clock, StoredKeys, XmlKeyManager, braced};
use parking_lot::{Mutex, RwLock};
use rustnet_extensions_logging_abstractions::{ILogger, log_debug, log_error, log_warning};
use rustnet_system::{DateTimeOffset, Guid, Result, TimeSpan};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;

/// `KeyPropagationWindow`: how long until every server has seen a new key.
/// The next key is made this long before it is needed.
const PROPAGATION: TimeSpan = TimeSpan::from_dhms(2, 0, 0, 0);
/// `KeyRingRefreshPeriod`: how often the stored keys are read again, at most.
/// Less than the time above, so that no server misses a key.
const REFRESH_PERIOD: TimeSpan = TimeSpan::from_dhms(1, 0, 0, 0);
/// How long to go on with the keys in memory when they can't be read again.
const RETRY_PERIOD: TimeSpan = TimeSpan::from_dhms(0, 0, 2, 0);
/// The same while no key can protect: it should end soon, but not every
/// request should read the keys.
const NO_KEY_RETRY_PERIOD: TimeSpan = TimeSpan::from_dhms(0, 0, 0, 5);
/// For this long after the start, an unknown key is looked for in the
/// repository: servers that start together may each make a first key.
const STARTUP_WINDOW: TimeSpan = TimeSpan::from_dhms(0, 0, 1, 0);

fn after(time: DateTimeOffset, span: TimeSpan) -> DateTimeOffset {
    time.add(span).unwrap_or(DateTimeOffset::MAX_VALUE)
}

fn before(time: DateTimeOffset, span: TimeSpan) -> DateTimeOffset {
    time.subtract(span).unwrap_or(DateTimeOffset::MIN_VALUE)
}

/// `DefaultKeyResolution`
struct Resolution<'a> {
    /// The key that should protect new data.
    default: Option<&'a Key>,
    /// Without one, the key to use if no new key can be made.
    fallback: Option<&'a Key>,
    should_generate: bool,
    /// When a key made now should take over.
    next_activation: DateTimeOffset,
}

/// The first of `keys` in the order in which servers should prefer them:
/// the newest that all have seen, else the oldest that some may not have.
/// Every server must come to the same answer.
fn preferred<'a>(
    now: DateTimeOffset,
    keys: impl Iterator<Item = &'a Key> + Clone,
    age: fn(&Key) -> DateTimeOffset,
) -> Option<&'a Key> {
    let cutoff = before(now, PROPAGATION);
    let seen = keys.clone().filter(|key| key.creation_date <= cutoff);
    let id = |key: &Key| key.id.to_be_bytes();
    seen.min_by_key(|key| (Reverse(age(key)), id(key)))
        .or_else(|| keys.filter(|key| key.creation_date > cutoff).min_by_key(|key| (age(key), id(key))))
}

/// `DefaultKeyResolver.ResolveDefaultKeyPolicy(now, allKeys)`
fn resolve(now: DateTimeOffset, keys: &[Key]) -> Resolution<'_> {
    let activated = keys.iter().filter(|key| key.activation_date <= after(now, CLOCK_SKEW));
    // Revoking a key also ends the use of those before it: they had been
    // replaced already.
    let revoked = activated.clone().filter(|key| key.revoked).map(Key::activation_date).max();
    let usable = activated.filter(|key| {
        !key.revoked && !key.is_expired(now) && revoked.is_none_or(|revoked| key.activation_date >= revoked)
    });
    let default = preferred(now, usable, Key::activation_date);
    let Some(default) = default else {
        let unrevoked = keys.iter().filter(|key| !key.revoked);
        return Resolution {
            default: None,
            fallback: preferred(now, unrevoked, Key::creation_date),
            should_generate: true,
            // Not before a revoked key, or it would count as replaced by it.
            next_activation: revoked.map_or(now, |revoked| revoked.max(now)),
        };
    };
    // Whether a key takes over when the default expires.
    let has_next = keys.iter().any(|key| {
        key.activation_date <= after(default.expiration_date, CLOCK_SKEW)
            && !key.is_expired(after(now, PROPAGATION))
            && !key.revoked
    });
    Resolution {
        default: Some(default),
        fallback: None,
        should_generate: !has_next,
        next_activation: default.expiration_date,
    }
}

/// `KeyRing`: the keys at one time.
pub(crate) struct KeyRing {
    /// The key for new data, or why there is none.
    default: Result<(Guid, Arc<Encryptor>)>,
    keys: HashMap<Guid, (Arc<Encryptor>, bool)>,
    /// When to read the keys again.
    expires: DateTimeOffset,
    /// The version of the key manager it was read at.
    version: u64,
}

impl KeyRing {
    pub fn default_key(&self) -> Result<(Guid, &Encryptor)> {
        self.default.as_ref().map(|(id, encryptor)| (*id, &**encryptor)).map_err(Clone::clone)
    }

    /// The key's encryptor, and whether it is revoked.
    pub fn find(&self, id: &Guid) -> Option<(&Encryptor, bool)> {
        self.keys.get(id).map(|(encryptor, revoked)| (&**encryptor, *revoked))
    }
}

/// `KeyRingProvider`: reads the keys when needed and keeps them.
pub(crate) struct KeyRingProvider {
    manager: Arc<XmlKeyManager>,
    auto_generate_keys: bool,
    new_key_lifetime: TimeSpan,
    logger: Arc<dyn ILogger>,
    clock: Clock,
    current: RwLock<Option<Arc<KeyRing>>>,
    /// Held while reading keys.
    refreshing: Mutex<()>,
    started: DateTimeOffset,
}

impl KeyRingProvider {
    pub fn new(
        manager: Arc<XmlKeyManager>,
        auto_generate_keys: bool,
        new_key_lifetime: TimeSpan,
        logger: Arc<dyn ILogger>,
        clock: Clock,
    ) -> Self {
        Self {
            manager,
            auto_generate_keys,
            new_key_lifetime,
            logger,
            started: clock(),
            clock,
            current: RwLock::default(),
            refreshing: Mutex::default(),
        }
    }

    /// The current keys. Only the first call, one a day and those after a
    /// key was made or revoked read the repository.
    pub fn current(&self) -> Result<Arc<KeyRing>> {
        let is_current = |ring: &Arc<KeyRing>| ring.version == self.manager.version() && (self.clock)() < ring.expires;
        let existing = self.current.read().clone();
        let guard = match existing {
            Some(ring) if is_current(&ring) => return Ok(ring),
            // One thread reads. The others go on with what there is, unless
            // that may have a key that was just revoked.
            Some(ring) if ring.version == self.manager.version() => match self.refreshing.try_lock() {
                Some(guard) => guard,
                None => return Ok(ring),
            },
            _ => self.refreshing.lock(),
        };
        let existing = self.current.read().clone();
        if let Some(ring) = existing.as_ref().filter(|ring| is_current(ring)) {
            return Ok(ring.clone());
        }
        let result = self.load();
        let ring = match (result, existing) {
            (Ok(ring), _) => ring,
            (Err(error), Some(old)) if old.version == self.manager.version() => {
                log_error!(
                    self.logger,
                    event_id = 60,
                    exception = &error,
                    "An error occurred while refreshing the key ring. Will try again in 2 minutes."
                );
                KeyRing {
                    default: old.default.clone(),
                    keys: old.keys.clone(),
                    expires: after((self.clock)(), RETRY_PERIOD),
                    version: old.version,
                }
            }
            (Err(error), _) => return Err(error),
        };
        let ring = Arc::new(ring);
        *self.current.write() = Some(ring.clone());
        drop(guard);
        Ok(ring)
    }

    /// The keys after `old` turned out not to have one. Reads them again
    /// only shortly after the start, or anyone could cause reads with
    /// made-up payloads.
    pub fn newer_than(&self, old: &Arc<KeyRing>) -> Result<Option<Arc<KeyRing>>> {
        if (self.clock)() >= after(self.started, STARTUP_WINDOW) {
            return Ok(None);
        }
        let _guard = self.refreshing.lock();
        if let Some(ring) = self.current.read().as_ref().filter(|ring| !Arc::ptr_eq(ring, old)) {
            return Ok(Some(ring.clone()));
        }
        let ring = Arc::new(self.load()?);
        *self.current.write() = Some(ring.clone());
        Ok(Some(ring))
    }

    /// `CreateCacheableKeyRing`: reads the keys, and makes one if needed.
    /// Only fails if the keys can't be read: when a new one can't be stored,
    /// data can still be read.
    fn load(&self) -> Result<KeyRing> {
        let now = (self.clock)();
        let mut version = self.manager.version();
        let StoredKeys { mut keys, revoked_before, .. } = self.manager.read_keys()?;
        let resolution = resolve(now, &keys);
        let mut problem = None;
        if resolution.should_generate && self.auto_generate_keys {
            // A clock that is ahead may have revoked all keys until then.
            let creation = revoked_before.map_or(now, |date| date.max(now));
            match self.manager.create_key(creation, resolution.next_activation, after(now, self.new_key_lifetime)) {
                Ok(key) => {
                    let read_at = self.manager.version();
                    // Other servers may have made one too: all should pick the same.
                    match self.manager.get_all_keys() {
                        Ok(all) => (keys, version) = (all, read_at),
                        Err(error) => {
                            // Without what other threads may have changed.
                            version += 1;
                            problem = Some(error);
                        }
                    }
                    if !keys.iter().any(|existing| existing.id == key.id) {
                        // The repository takes a while to show it.
                        keys.push(key);
                    }
                }
                Err(error) => problem = Some(error),
            }
        }
        if let Some(error) = &problem {
            log_error!(
                self.logger,
                event_id = 62,
                exception = error,
                "An error occurred while adding a key to the key ring. Will try again soon."
            );
        }
        let resolution = resolve(now, &keys);
        let default = resolution.default.or_else(|| {
            let key = resolution.fallback?;
            log_warning!(
                self.logger,
                event_id = 61,
                "Key {KeyId} protects new data although it has expired or was replaced, because there is no new key.",
                braced(&key.id)
            );
            Some(key)
        });
        if let Some(key) = default {
            log_debug!(self.logger, event_id = 2, "Using key {KeyId} as the default key.", braced(&key.id));
        }
        let expires = match default {
            Some(key) if key.expiration_date > now && problem.is_none() => {
                // Servers that started together shouldn't all read at once.
                let jitter =
                    i64::from(u16::from_be_bytes(random()?)) * (REFRESH_PERIOD.ticks() / 5) / i64::from(u16::MAX);
                after(now, TimeSpan::from_ticks(REFRESH_PERIOD.ticks() - jitter)).min(key.expiration_date)
            }
            Some(_) => after(now, RETRY_PERIOD),
            None => after(now, NO_KEY_RETRY_PERIOD),
        };
        Ok(KeyRing {
            default: default
                .map(|key| (key.id, key.encryptor.clone()))
                .ok_or_else(|| problem.unwrap_or_else(no_default_key)),
            expires,
            version,
            keys: keys.iter().map(|key| (key.id, (key.encryptor.clone(), key.revoked))).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::EphemeralXmlRepository;
    use crate::{AuthenticatedEncryptorConfiguration, IXmlRepository};
    use rustnet_extensions_logging_abstractions::NullLogger;
    use rustnet_system::Exception;
    use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};

    /// A repository that several "servers" share, on one clock.
    #[derive(Default)]
    struct World {
        repository: EphemeralXmlRepository,
        hours: AtomicI64,
        seconds: AtomicI64,
        reads: AtomicUsize,
        broken: AtomicBool,
        read_only: AtomicBool,
        /// If not zero, the reads that still work; then they fail.
        reads_left: AtomicI64,
    }

    impl IXmlRepository for World {
        fn get_all_elements(&self) -> Result<Vec<String>> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let left = self.reads_left.load(Ordering::SeqCst);
            if left > 0 {
                self.reads_left.store(if left == 1 { -1 } else { left - 1 }, Ordering::SeqCst);
            }
            if self.broken.load(Ordering::SeqCst) || left < 0 {
                return Err(Exception::io("broken"));
            }
            self.repository.get_all_elements()
        }

        fn store_element(&self, element: &str, friendly_name: &str) -> Result<()> {
            if self.read_only.load(Ordering::SeqCst) {
                return Err(Exception::io("read-only"));
            }
            self.repository.store_element(element, friendly_name)
        }
    }

    fn start() -> DateTimeOffset {
        DateTimeOffset::parse("2026-01-01T00:00:00Z").unwrap()
    }

    fn at(hours: i64) -> DateTimeOffset {
        after(start(), TimeSpan::from_hms(hours, 0, 0))
    }

    impl World {
        fn wait(&self, hours: i64) {
            self.hours.fetch_add(hours, Ordering::SeqCst);
        }

        fn server_with(self: &Arc<Self>, auto_generate_keys: bool) -> KeyRingProvider {
            self.server_ahead(auto_generate_keys, 0)
        }

        /// A server whose clock is some seconds ahead.
        fn server_ahead(self: &Arc<Self>, auto_generate_keys: bool, ahead: i64) -> KeyRingProvider {
            let world = self.clone();
            let clock: Clock = Arc::new(move || {
                let seconds = world.seconds.load(Ordering::SeqCst) + ahead;
                after(at(world.hours.load(Ordering::SeqCst)), TimeSpan::from_hms(0, 0, seconds))
            });
            let logger = NullLogger::instance();
            let configuration = AuthenticatedEncryptorConfiguration::default();
            let manager = Arc::new(XmlKeyManager::new(self.clone(), configuration, logger.clone(), clock.clone()));
            KeyRingProvider::new(manager, auto_generate_keys, TimeSpan::from_dhms(90, 0, 0, 0), logger, clock)
        }

        fn server(self: &Arc<Self>) -> KeyRingProvider {
            self.server_with(true)
        }
    }

    fn default_of(server: &KeyRingProvider) -> Guid {
        server.current().unwrap().default_key().unwrap().0
    }

    /// A key with times in hours.
    fn key(created: i64, activated: i64, expires: i64) -> Key {
        let encryptor = Encryptor::new(AuthenticatedEncryptorConfiguration::default(), &[1; 64]).unwrap();
        Key {
            id: Guid::new_guid(),
            creation_date: at(created),
            activation_date: at(activated),
            expiration_date: at(expires),
            revoked: false,
            encryptor: Arc::new(encryptor),
        }
    }

    #[test]
    fn resolves_the_default_key() {
        let check = |now: i64, keys: &[Key], default: Option<usize>, fallback: Option<usize>, generate: bool| {
            let found = resolve(at(now), keys);
            let index = |key: Option<&Key>| key.map(|key| keys.iter().position(|k| k.id == key.id).unwrap());
            assert_eq!(
                (index(found.default), index(found.fallback), found.should_generate),
                (default, fallback, generate)
            );
        };
        check(0, &[], None, None, true);
        // One key: a next one is due two days before it expires.
        check(100, &[key(0, 0, 1000)], Some(0), None, false);
        check(951, &[key(0, 0, 1000)], Some(0), None, false);
        check(952, &[key(0, 0, 1000)], Some(0), None, true);
        check(1000, &[key(0, 0, 1000)], None, Some(0), true);
        // The newest activated key, once every server has seen it.
        check(100, &[key(0, 0, 1000), key(10, 20, 1000)], Some(1), None, false);
        check(30, &[key(-100, 0, 1000), key(10, 20, 1000)], Some(0), None, false);
        check(100, &[key(0, 0, 1000), key(10, 200, 1000)], Some(0), None, false);
        // Several new keys: the oldest.
        check(30, &[key(10, 20, 1000), key(5, 5, 1000)], Some(1), None, false);
        // A gap between the keys.
        check(960, &[key(0, 0, 1000), key(900, 1001, 2000)], Some(0), None, true);
        // Revoking the newest doesn't bring back older ones.
        let mut revoked = key(10, 20, 1000);
        revoked.revoked = true;
        check(100, &[key(0, 0, 1000), revoked.clone()], None, Some(0), true);
        check(100, &[revoked], None, None, true);
        // The next key takes over even if some servers may not have seen it.
        check(1000, &[key(0, 0, 1000), key(980, 1000, 2000)], Some(1), None, false);
        // The replacement of a revoked key.
        let mut old = key(0, 0, 1000);
        old.revoked = true;
        check(100, &[old, key(99, 99, 1000)], Some(1), None, false);
        // Not active yet.
        check(100, &[key(0, 200, 1000)], None, Some(0), true);
    }

    #[test]
    fn equal_keys_have_one_order() {
        let (a, b) = (key(0, 0, 1000), key(0, 0, 1000));
        let keys = [[a.clone(), b.clone()], [b, a]];
        for now in [10, 100] {
            let [first, second] = [0, 1].map(|i| resolve(at(now), &keys[i]).default.unwrap().id);
            assert_eq!(first, second);
        }
    }

    #[test]
    fn keys_rotate_and_every_server_has_the_next_in_time() {
        let world = Arc::new(World::default());
        let (a, b) = (world.server(), world.server());
        let first = default_of(&a);
        assert_eq!(default_of(&b), first);
        let mut defaults = vec![first];
        // Two years, on servers that look at different times.
        for hour in 0..2 * 365 * 24 {
            world.wait(1);
            let used = default_of(if hour % 2 == 0 { &a } else { &b });
            if defaults.last() != Some(&used) {
                assert!(!defaults.contains(&used), "went back to an old key");
                defaults.push(used);
            }
            assert!(a.current().unwrap().find(&default_of(&b)).is_some(), "hour {hour}: unknown to the other server");
            assert!(b.current().unwrap().find(&default_of(&a)).is_some(), "hour {hour}: unknown to the other server");
        }
        let keys = a.manager.get_all_keys().unwrap();
        assert!((8..=10).contains(&defaults.len()), "{} keys", defaults.len());
        assert!(keys.len() <= defaults.len() + 1, "{} of {} keys used", defaults.len(), keys.len());
        assert!(a.current().unwrap().find(&first).is_some(), "old data can still be read");
    }

    #[test]
    fn keys_are_read_once_a_day() {
        let world = Arc::new(World::default());
        let server = world.server();
        default_of(&server);
        let reads = world.reads.load(Ordering::SeqCst);
        for _ in 0..19 {
            world.wait(1);
            default_of(&server);
        }
        assert_eq!(world.reads.load(Ordering::SeqCst), reads);
        world.wait(5);
        default_of(&server);
        assert_eq!(world.reads.load(Ordering::SeqCst), reads + 1);
    }

    #[test]
    fn a_broken_repository_keeps_the_keys_in_memory() {
        let world = Arc::new(World::default());
        let server = world.server();
        let first = default_of(&server);
        world.broken.store(true, Ordering::SeqCst);
        world.wait(24);
        assert_eq!(default_of(&server), first);
        let reads = world.reads.load(Ordering::SeqCst);
        assert_eq!(default_of(&server), first);
        assert_eq!(world.reads.load(Ordering::SeqCst), reads, "doesn't try again at once");
        assert!(world.server().current().is_err());
        // But not one that may have been revoked.
        server.manager.revoke_key(first, None).unwrap();
        assert!(server.current().is_err());
        world.broken.store(false, Ordering::SeqCst);
        assert_ne!(default_of(&server), first);
    }

    #[test]
    fn a_repository_that_cannot_be_written_to() {
        let world = Arc::new(World::default());
        let (server, other) = (world.server(), world.server());
        let first = default_of(&server);
        default_of(&other);
        world.read_only.store(true, Ordering::SeqCst);
        world.wait(89 * 24);
        assert_eq!((default_of(&server), default_of(&world.server())), (first, first), "good for another day");
        world.wait(2 * 24);
        assert_eq!(default_of(&world.server()), first, "better an expired key than none");

        // A revocation counts even if the key can't be replaced.
        world.read_only.store(false, Ordering::SeqCst);
        world.server_with(false).manager.revoke_key(first, None).unwrap();
        world.read_only.store(true, Ordering::SeqCst);
        world.wait(1);
        for server in [&other, &world.server()] {
            let ring = server.current().unwrap();
            assert_eq!(ring.default_key().err().unwrap().message(), "read-only");
            assert!(ring.find(&first).unwrap().1);
        }
        let reads = world.reads.load(Ordering::SeqCst);
        other.current().unwrap();
        assert_eq!(world.reads.load(Ordering::SeqCst), reads, "doesn't try again at once");
        world.read_only.store(false, Ordering::SeqCst);
        world.wait(1);
        assert_ne!(default_of(&other), first);
    }

    #[test]
    fn a_repository_that_fails_after_a_key_was_made() {
        let world = Arc::new(World::default());
        let server = world.server();
        let first = default_of(&server);
        world.wait(89 * 24);
        world.reads_left.store(1, Ordering::SeqCst);
        assert_eq!(default_of(&server), first);
        assert_eq!(default_of(&server), first);
        world.reads_left.store(0, Ordering::SeqCst);
        world.wait(2 * 24);
        let next = default_of(&server);
        assert_ne!(next, first);
        let keys = server.manager.get_all_keys().unwrap();
        assert_eq!(keys.len(), 2, "the key made then is used");
    }

    #[test]
    fn revoking_all_keys_with_a_clock_that_is_ahead() {
        let world = Arc::new(World::default());
        let server = world.server();
        let first = default_of(&server);
        server.manager.revoke_all_keys(at(3), None).unwrap();
        let next = default_of(&server);
        assert_ne!(next, first);
        for _ in 0..100 {
            world.wait(1);
            assert_eq!((default_of(&server), default_of(&world.server())), (next, next));
        }
        assert_eq!(server.manager.get_all_keys().unwrap().len(), 2);
    }

    #[test]
    fn a_key_made_after_a_revocation_that_is_ahead_can_be_revoked() {
        let world = Arc::new(World::default());
        let server = world.server();
        default_of(&server);
        server.manager.revoke_all_keys(at(24), None).unwrap();
        let leaked = default_of(&server);
        world.wait(1);
        server.manager.revoke_all_keys(at(1), None).unwrap();
        let next = default_of(&server);
        assert_ne!(next, leaked);
        assert!(server.current().unwrap().find(&leaked).unwrap().1);
        assert_eq!(default_of(&world.server()), next);
    }

    #[test]
    fn revoking_all_keys_covers_dates_that_are_not_exact() {
        let world = Arc::new(World::default());
        let server = world.server();
        let is_revoked = |id| server.manager.get_all_keys().unwrap().iter().any(|key| key.id == id && key.revoked);
        default_of(&server);
        // The replacement was made at 0, though it says 240.
        server.manager.revoke_all_keys(at(240), None).unwrap();
        let replacement = default_of(&server);
        world.wait(300);
        server.manager.revoke_all_keys(at(50), None).unwrap();
        assert!(is_revoked(replacement));

        // A key of a server whose clock is three minutes ahead.
        let key = world.server_ahead(true, 180).manager.create_new_key(at(300), at(5000)).unwrap();
        server.manager.revoke_all_keys(at(299), None).unwrap();
        assert!(!is_revoked(key.id), "it is certainly newer");
        world.seconds.store(1, Ordering::SeqCst);
        server.manager.revoke_all_keys(at(300), None).unwrap();
        assert!(is_revoked(key.id));
        let next = default_of(&server);
        assert!(!is_revoked(next));

        // A clock that is far ahead, and a key that only other servers can use.
        let far = world.server_ahead(true, 7200).manager.create_new_key(at(302), at(5000)).unwrap();
        let foreign = Guid::new_guid();
        world.store_element(&format!("<key id=\"{foreign}\" version=\"1\"/>"), "foreign").unwrap();
        server.manager.revoke_all_keys(at(200), None).unwrap();
        assert!(!is_revoked(far.id) && server.manager.read_keys().unwrap().unusable == [foreign]);
        server.manager.revoke_all_keys(at(300), None).unwrap();
        assert!(is_revoked(far.id) && server.manager.read_keys().unwrap().unusable.is_empty());
    }

    #[test]
    fn revoking_all_keys_when_they_cannot_be_read() {
        let world = Arc::new(World::default());
        let server = world.server();
        let first = default_of(&server);
        world.wait(1);
        world.broken.store(true, Ordering::SeqCst);
        assert!(server.manager.revoke_all_keys(at(1), None).is_err());
        world.broken.store(false, Ordering::SeqCst);
        assert!(server.current().unwrap().find(&first).unwrap().1, "what can be revoked is");
        server.manager.revoke_all_keys(at(1), None).unwrap();
    }

    #[test]
    fn a_revoked_key_of_a_server_whose_clock_is_ahead() {
        let world = Arc::new(World::default());
        // An old key, which must not come back.
        let old = default_of(&world.server());
        world.wait(100 * 24);
        let revoked = default_of(&world.server_ahead(true, 180));
        assert_ne!(revoked, old);
        let server = world.server();
        server.manager.revoke_key(revoked, None).unwrap();
        let next = default_of(&server);
        assert!(next != revoked && next != old);
        for _ in 0..10 {
            world.seconds.fetch_add(60, Ordering::SeqCst);
            assert_eq!((default_of(&server), default_of(&world.server())), (next, next));
        }
        assert_eq!(server.manager.get_all_keys().unwrap().len(), 3);
    }

    #[test]
    fn a_short_failure_at_the_start_ends_soon() {
        let world = Arc::new(World::default());
        world.read_only.store(true, Ordering::SeqCst);
        let server = world.server();
        assert!(server.current().unwrap().default_key().is_err());
        world.read_only.store(false, Ordering::SeqCst);
        world.seconds.store(5, Ordering::SeqCst);
        default_of(&server);
    }

    #[test]
    fn a_revoked_key_is_replaced_at_once() {
        let world = Arc::new(World::default());
        let (server, other) = (world.server(), world.server());
        let first = default_of(&server);
        default_of(&other);
        server.manager.revoke_key(first, Some("lost")).unwrap();
        let ring = server.current().unwrap();
        assert_ne!(ring.default_key().unwrap().0, first);
        assert!(ring.find(&first).unwrap().1);
        world.wait(24);
        let ring = other.current().unwrap();
        assert!(ring.default_key().unwrap().0 != first && ring.find(&first).unwrap().1);
        for _ in 0..10 {
            world.wait(12);
            assert_eq!(
                (default_of(&server), default_of(&other)),
                (ring.default_key().unwrap().0, ring.default_key().unwrap().0)
            );
        }
        assert_eq!(server.manager.get_all_keys().unwrap().len(), 2, "replaced once");
        world.wait(1);
        server.manager.revoke_all_keys(at(world.hours.load(Ordering::SeqCst)), None).unwrap();
        let ring = server.current().unwrap();
        assert_eq!(ring.keys.values().filter(|(_, revoked)| !revoked).count(), 1, "only the new key is good");
    }

    #[test]
    fn without_automatic_keys() {
        let world = Arc::new(World::default());
        let server = world.server_with(false);
        let error = server.current().unwrap().default_key().err().unwrap();
        assert!(error.message().contains("auto-generation of keys is disabled"));
        let key = server.manager.create_new_key(at(0), at(200)).unwrap();
        assert_eq!(default_of(&server), key.id);
        // Better an expired key than none.
        world.wait(300);
        assert_eq!(default_of(&server), key.id);
        assert_eq!(server.manager.get_all_keys().unwrap().len(), 1);
        server.manager.revoke_key(key.id, None).unwrap();
        assert!(server.current().unwrap().default_key().is_err());
    }

    #[test]
    fn an_unknown_key_is_looked_for_only_after_the_start() {
        let world = Arc::new(World::default());
        let server = world.server();
        let ring = server.current().unwrap();
        let key = world.server().manager.create_new_key(at(0), at(1000)).unwrap();
        assert!(ring.find(&key.id).is_none());
        let newer = server.newer_than(&ring).unwrap().unwrap();
        assert!(newer.find(&key.id).is_some());
        assert!(Arc::ptr_eq(&server.newer_than(&ring).unwrap().unwrap(), &newer), "read once for both");
        world.wait(1);
        assert!(server.newer_than(&newer).unwrap().is_none());
    }

    #[test]
    fn many_threads_make_one_key() {
        let world = Arc::new(World::default());
        let server = world.server();
        let ids: Vec<Guid> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8).map(|_| scope.spawn(|| default_of(&server))).collect();
            threads.into_iter().map(|thread| thread.join().unwrap()).collect()
        });
        assert!(ids.iter().all(|id| *id == ids[0]));
        assert_eq!(server.manager.get_all_keys().unwrap().len(), 1);
    }
}
