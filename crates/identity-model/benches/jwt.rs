//! `cargo bench -p rustnet-identity-model`

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet_identity_model::*;
use std::hint::black_box;

fn validation(c: &mut Criterion) {
    let keys = JsonWebKeySet::new(include_str!("../tests/data/jwks.json")).unwrap();
    let tokens: serde_json::Value = serde_json::from_str(include_str!("../tests/data/tokens.json")).unwrap();
    let mut parameters = TokenValidationParameters {
        valid_issuer: Some("https://login.example.com".into()),
        valid_audience: Some("orders".into()),
        issuer_signing_keys: keys.get_signing_keys().to_vec(),
        ..Default::default()
    };
    parameters.issuer_signing_keys.push(SymmetricSecurityKey::new((0..64).collect::<Vec<u8>>()).into());
    let handler = JsonWebTokenHandler::new();
    for algorithm in ["HS256", "RS256", "ES256"] {
        let token = tokens[algorithm].as_str().unwrap();
        c.bench_function(&format!("validate {algorithm}"), |b| {
            b.iter(|| handler.validate_token(black_box(token), &parameters).unwrap());
        });
    }
}

criterion_group!(benches, validation);
criterion_main!(benches);
