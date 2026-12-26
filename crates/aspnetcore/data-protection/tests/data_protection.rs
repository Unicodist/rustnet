//! The key ring on disk, registration, and data of ASP.NET Core.

use rustnet_aspnetcore_data_protection::*;
use rustnet_extensions_dependency_injection::*;
use rustnet_extensions_hosting_abstractions::{IHostEnvironment, IHostedService};
use rustnet_system::{DateTimeOffset, Exception, ExceptionKind, Guid, Result, TimeSpan};
use rustnet_threading::CancellationToken;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const ALGORITHMS: [(EncryptionAlgorithm, ValidationAlgorithm, &str); 6] = [
    (EncryptionAlgorithm::Aes128Cbc, ValidationAlgorithm::HmacSha512, "AES_128_CBC"),
    (EncryptionAlgorithm::Aes192Cbc, ValidationAlgorithm::HmacSha256, "AES_192_CBC"),
    (EncryptionAlgorithm::Aes256Cbc, ValidationAlgorithm::HmacSha256, "AES_256_CBC"),
    (EncryptionAlgorithm::Aes128Gcm, ValidationAlgorithm::HmacSha256, "AES_128_GCM"),
    (EncryptionAlgorithm::Aes192Gcm, ValidationAlgorithm::HmacSha256, "AES_192_GCM"),
    (EncryptionAlgorithm::Aes256Gcm, ValidationAlgorithm::HmacSha256, "AES_256_GCM"),
];

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name)
}

/// A provider that uses the keys of `directory` and makes none.
fn existing_keys(directory: &Path, application: Option<&str>) -> Arc<dyn IDataProtectionProvider> {
    let options = KeyManagementOptions {
        auto_generate_keys: false,
        xml_repository: Some(Arc::new(FileSystemXmlRepository::new(directory))),
        ..Default::default()
    };
    DataProtectionProvider::create_with(options, application).unwrap()
}

fn assert_refused<T: std::fmt::Debug>(result: Result<T>, message: &str) {
    let error = result.unwrap_err();
    assert_eq!(error.kind(), &ExceptionKind::CryptographicException, "{error}");
    assert!(error.message().contains(message), "{error}");
}

#[test]
fn reads_what_aspnet_core_protected() {
    for (.., name) in ALGORITHMS {
        let provider = existing_keys(&data(name), Some("app"));
        let payloads = std::fs::read_to_string(data(name).join("payloads.txt")).unwrap();
        let payloads: Vec<&str> = payloads.lines().collect();
        let one = provider.create_protector("one");
        assert_eq!(one.unprotect_string(payloads[0]).unwrap(), "hello wörld", "{name}");
        let three = provider.create_protector_for(["one", "two", "é"]).unwrap();
        assert_eq!(three.unprotect_string(payloads[1]).unwrap(), "");

        let expected = DateTimeOffset::parse("2090-01-01T00:00:00Z").unwrap();
        let timed = one.create_protector("two").to_time_limited_data_protector();
        assert_eq!(timed.unprotect_string_with_expiration(payloads[2]).unwrap(), ("timed".into(), expected));
        let timed = one.to_time_limited_data_protector();
        assert_eq!(timed.create_protector("two").unprotect_string(payloads[3]).unwrap(), "timed2");
        assert_refused(timed.unprotect_string(payloads[4]), "The payload expired at 01/01/2020 00:00:00 +00:00.");
        assert_eq!(provider.create_protector("").unprotect_string(payloads[5]).unwrap(), "x".repeat(1000));

        assert_refused(three.unprotect_string(payloads[0]), "The payload was invalid.");
        let other = existing_keys(&data(name), Some("other"));
        assert_refused(other.create_protector("one").unprotect_string(payloads[0]), "The payload was invalid.");
    }
}

#[test]
fn reads_revocations_of_aspnet_core() {
    let services = services(|builder| builder.persist_keys_to_file_system(data("revoked")));
    let keys = services.get_required_service::<XmlKeyManager>().unwrap().get_all_keys().unwrap();
    assert_eq!(keys.len(), 2);
    assert!(keys.iter().all(Key::is_revoked));
}

#[test]
fn every_algorithm_round_trips_and_keys_keep_theirs() {
    let directory = tempfile::tempdir().unwrap();
    let mut protected = Vec::new();
    for (encryption_algorithm, validation_algorithm, name) in ALGORITHMS {
        let manager_services = services(|builder| {
            builder.persist_keys_to_file_system(directory.path()).use_cryptographic_algorithms(
                AuthenticatedEncryptorConfiguration { encryption_algorithm, validation_algorithm },
            )
        });
        let manager = manager_services.get_required_service::<XmlKeyManager>().unwrap();
        // The only good key, so it is used.
        let now = DateTimeOffset::utc_now();
        let keys = manager.get_all_keys().unwrap();
        for key in &keys {
            assert!(!key.is_revoked());
        }
        let own = tempfile::tempdir().unwrap();
        let key = manager.create_new_key(now, now.add_days(90.0).unwrap()).unwrap();
        let file = format!("key-{}.xml", key.key_id());
        let xml = std::fs::read_to_string(directory.path().join(&file)).unwrap();
        assert!(xml.contains(name), "{xml}");
        std::fs::write(own.path().join(&file), xml).unwrap();
        let provider = existing_keys(own.path(), None);
        protected.push(provider.create_protector("p").protect_string(name).unwrap());
    }
    let provider = existing_keys(directory.path(), None);
    for (payload, (.., name)) in protected.iter().zip(ALGORITHMS) {
        assert_eq!(provider.create_protector("p").unprotect_string(payload).unwrap(), name);
    }
}

fn services(configure: impl FnOnce(DataProtectionBuilder<'_>) -> DataProtectionBuilder<'_>) -> ServiceProvider {
    let mut services = ServiceCollection::new();
    configure(services.add_data_protection());
    services.build_service_provider().unwrap()
}

fn provider_of(services: &ServiceProvider) -> Arc<dyn IDataProtectionProvider> {
    services.get_required_service().unwrap()
}

#[test]
fn keys_outlive_the_application() {
    let directory = tempfile::tempdir().unwrap();
    let keys = directory.path().join("a").join("keys");
    let start = || provider_of(&services(|b| b.persist_keys_to_file_system(&keys).set_application_name("shop")));
    let protected = start().create_protector("p").protect(b"data").unwrap();
    assert_eq!(start().create_protector("p").unprotect(&protected).unwrap(), b"data");

    let files: Vec<_> = std::fs::read_dir(&keys).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(files.len(), 1, "one key and no temporary file: {files:?}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&files[0]), mode(&keys)), (0o600, 0o700));
    }

    // `Create(keyDirectory)` has no application name.
    let plain = DataProtectionProvider::create_in(&keys).unwrap();
    assert_refused(plain.create_protector("p").unprotect(&protected), "The payload was invalid.");
    let nested = plain.create_protector("shop").create_protector("p");
    assert_eq!(nested.unprotect(&protected).unwrap(), b"data", "the name is the first purpose");
}

struct Environment(PathBuf);

impl IHostEnvironment for Environment {
    fn environment_name(&self) -> &str {
        "Production"
    }
    fn application_name(&self) -> &str {
        "app"
    }
    fn content_root_path(&self) -> &Path {
        &self.0
    }
}

#[test]
fn applications_are_kept_apart_by_their_directory() {
    let directory = tempfile::tempdir().unwrap();
    let start = |root: &str, name: Option<&str>| {
        let mut services = ServiceCollection::new();
        services.add_singleton_instance::<dyn IHostEnvironment>(Arc::new(Environment(root.into())));
        let builder = services.add_data_protection().persist_keys_to_file_system(directory.path());
        if let Some(name) = name {
            builder.set_application_name(name);
        }
        provider_of(&services.build_service_provider().unwrap()).create_protector("p")
    };
    let protected = start("/srv/a", None).protect_string("x").unwrap();
    assert_eq!(start("/srv/a", None).unprotect_string(&protected).unwrap(), "x");
    assert!(start("/srv/b", None).unprotect_string(&protected).is_err());
    let protected = start("/srv/a", Some("shop")).protect_string("x").unwrap();
    assert_eq!(start("/srv/b", Some("shop")).unprotect_string(&protected).unwrap(), "x");
}

/// The messages of ASP.NET Core 10.
#[test]
fn bad_payloads_are_refused() {
    let provider = EphemeralDataProtectionProvider::new().unwrap();
    let protector = provider.create_protector("a");
    let good = protector.protect(b"123").unwrap();
    let changed = |i: usize| {
        let mut payload = good.clone();
        payload[i] ^= 1;
        protector.unprotect(&payload)
    };
    let not_ours = "was not protected with this protection provider";
    for payload in [&[] as &[u8], &[0; 10], &[0; 100]] {
        assert_refused(protector.unprotect(payload), not_ours);
    }
    assert_refused(changed(0), not_ours);
    assert_refused(changed(3), "protected with a newer version of the protection provider.");
    assert_refused(changed(5), "was not found in the key ring");
    assert_refused(changed(good.len() - 1), "The payload was invalid.");
    assert_refused(protector.unprotect(&good[..20]), "The payload was invalid.");
    assert_refused(provider.create_protector("b").unprotect(&good), "The payload was invalid.");
    assert_refused(protector.unprotect_string("!!!"), "Refer to the inner exception");
    assert_refused(protector.unprotect_string(""), not_ours);
    assert_refused(protector.to_time_limited_data_protector().unprotect(&good), "The payload was invalid.");
    let bytes = protector.protect(&[0xFF, 0xFE]).unwrap();
    assert_eq!(protector.unprotect(&bytes).unwrap(), [0xFF, 0xFE]);

    let error = provider.create_protector_for([]).err().unwrap();
    assert_eq!(error.kind(), &ExceptionKind::ArgumentException);
}

#[test]
fn time_limits() {
    let provider = EphemeralDataProtectionProvider::new().unwrap();
    let protector = provider.create_protector("a").to_time_limited_data_protector();
    let hour = TimeSpan::from_hms(1, 0, 0);
    let before = DateTimeOffset::utc_now().add(hour).unwrap();
    let (data, expiration) = protector.unprotect_with_expiration(&protector.protect_for(b"x", hour).unwrap()).unwrap();
    assert!(data == b"x" && expiration >= before);
    let expired = protector.protect_string_for("x", TimeSpan::from_hms(0, 0, -1)).unwrap();
    assert_refused(protector.unprotect_string(&expired), "The payload expired at ");
    let forever = protector.protect_string("x").unwrap();
    assert_eq!(protector.unprotect_string_with_expiration(&forever).unwrap(), ("x".into(), DateTimeOffset::MAX_VALUE));
    // Another purpose separates it from the protector it came from.
    assert!(provider.create_protector("a").unprotect_string(&forever).is_err());
}

#[test]
fn revoked_keys() {
    let services = services(|b| b.use_ephemeral_data_protection_provider());
    let protector = provider_of(&services).create_protector("a");
    let manager = services.get_required_service::<XmlKeyManager>().unwrap();
    let old = protector.protect(b"old").unwrap();
    let timed_old = protector.to_time_limited_data_protector().protect(b"old").unwrap();
    let expiration = DateTimeOffset::utc_now().add(TimeSpan::from_dhms(1, 0, 0, 0)).unwrap();
    let limited = protector.to_time_limited_data_protector().protect_until(b"token", expiration).unwrap();
    assert!(!protector.dangerous_unprotect(&old, false).unwrap().requires_migration);

    let id = manager.get_all_keys().unwrap()[0].key_id();
    manager.revoke_key(id, Some("<lost>")).unwrap();
    assert_refused(protector.unprotect(&old), "has been revoked.");
    assert_refused(protector.dangerous_unprotect(&old, false), "has been revoked.");
    let result = protector.dangerous_unprotect(&old, true).unwrap();
    assert_eq!(
        (result.plaintext.as_slice(), result.requires_migration, result.was_revoked),
        (b"old".as_slice(), true, true)
    );
    assert_eq!(protector.unprotect(&protector.protect(b"new").unwrap()).unwrap(), b"new");
    let timed = protector.to_time_limited_data_protector();
    let result = timed.dangerous_unprotect(&timed_old, true).unwrap();
    assert_eq!(
        (result.plaintext.as_slice(), result.requires_migration, result.was_revoked),
        (b"old".as_slice(), true, true)
    );
    assert_refused(timed.dangerous_unprotect(&timed_old, false), "has been revoked.");
    // Protecting it again without its time would make it last forever.
    assert!(!timed.dangerous_unprotect(&limited, true).unwrap().requires_migration);
    let (result, until) = timed.dangerous_unprotect_with_expiration(&limited, true).unwrap();
    assert!(result.requires_migration && result.was_revoked && until == expiration);
    assert_eq!(manager.get_all_keys().unwrap().len(), 2);
}

#[test]
fn wrong_options_are_reported() {
    let short = services(|b| {
        b.use_ephemeral_data_protection_provider().set_default_key_lifetime(TimeSpan::from_dhms(6, 23, 59, 59))
    });
    let error = short.get_required_service::<dyn IDataProtectionProvider>().err().unwrap();
    assert!(error.message().contains("at least one week"), "{error}");
    let none = services(|b| b.use_ephemeral_data_protection_provider().disable_automatic_key_generation());
    let error = provider_of(&none).create_protector("a").protect(b"x").unwrap_err();
    assert!(error.message().contains("An error occurred while trying to encrypt"), "{error}");
    assert!(error.inner_exception().unwrap().message().contains("auto-generation of keys is disabled"));
}

struct Broken;

impl IXmlRepository for Broken {
    fn get_all_elements(&self) -> Result<Vec<String>> {
        Err(Exception::io("The database is down."))
    }
    fn store_element(&self, _: &str, _: &str) -> Result<()> {
        unreachable!("must not add keys to a key ring that can't be read")
    }
}

#[tokio::test]
async fn keys_are_loaded_at_the_start() {
    let directory = tempfile::tempdir().unwrap();
    let good = services(|b| b.persist_keys_to_file_system(directory.path()));
    let service = good.get_required_service::<dyn IHostedService>().unwrap();
    service.start_async(CancellationToken::none()).await.unwrap();
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);

    // An application whose keys are out of reach still starts.
    let broken = services(|b| b.persist_keys_to(Arc::new(Broken)));
    let service = broken.get_required_service::<dyn IHostedService>().unwrap();
    service.start_async(CancellationToken::none()).await.unwrap();
    let error = provider_of(&broken).create_protector("a").protect(b"x").unwrap_err();
    assert_eq!(error.inner_exception().unwrap().message(), "The database is down.");
}

#[test]
fn unusable_files_are_left_out_but_broken_ones_are_not() {
    let directory = tempfile::tempdir().unwrap();
    let write = |name: &str, content: &str| std::fs::write(directory.path().join(name), content).unwrap();
    write("notes.txt", "not XML");
    write("other.xml", "<other/>");
    write(&format!("key-{}.xml", Guid::new_guid()), r#"<key id="x" version="1"/>"#);
    let protect = || {
        let provider = DataProtectionProvider::create_in(directory.path()).unwrap();
        provider.create_protector("a").protect(b"x")
    };
    protect().unwrap();
    write("broken.xml", "<revocation");
    assert!(protect().is_err(), "it could be a revocation");
}
