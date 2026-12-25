//! `cargo bench -p rustnet-aspnetcore-data-protection`

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet_aspnetcore_data_protection::*;
use std::hint::black_box;

fn protection(c: &mut Criterion) {
    // About the size of a sign-in cookie.
    let text = "claim ".repeat(50);
    for encryption_algorithm in [EncryptionAlgorithm::Aes256Cbc, EncryptionAlgorithm::Aes256Gcm] {
        let directory = tempfile::tempdir().unwrap();
        let options = KeyManagementOptions {
            authenticated_encryptor_configuration: AuthenticatedEncryptorConfiguration {
                encryption_algorithm,
                ..Default::default()
            },
            xml_repository: Some(std::sync::Arc::new(FileSystemXmlRepository::new(directory.path()))),
            ..Default::default()
        };
        let provider = DataProtectionProvider::create_with(options, Some("bench")).unwrap();
        let protector = provider.create_protector("cookies");
        let protected = protector.protect_string(&text).unwrap();
        c.bench_function(&format!("protect {encryption_algorithm:?}"), |b| {
            b.iter(|| protector.protect_string(black_box(&text)).unwrap());
        });
        c.bench_function(&format!("unprotect {encryption_algorithm:?}"), |b| {
            b.iter(|| protector.unprotect_string(black_box(&protected)).unwrap());
        });
    }
}

criterion_group!(benches, protection);
criterion_main!(benches);
