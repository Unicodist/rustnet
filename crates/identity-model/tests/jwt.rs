//! Creating and validating tokens, against tokens and keys made by PyJWT.

use rustnet_identity_model::*;
use rustnet_security_claims::{Claim, ClaimTypes, ClaimValueTypes, ClaimsIdentity};
use rustnet_system::{DateTime, Exception, Result};
use serde_json::{Value, json};

macro_rules! data {
    ($name:literal) => {
        include_str!(concat!("data/", $name))
    };
}

const PAIRS: [(&str, &str, &str); 3] = [
    (data!("es256.pub.pem"), data!("es256.key.pem"), data!("es256.old.key.pem")),
    (data!("es384.pub.pem"), data!("es384.key.pem"), data!("es384.old.key.pem")),
    (data!("es512.pub.pem"), data!("es512.key.pem"), data!("es512.old.key.pem")),
];

fn tokens() -> Vec<(String, String)> {
    let tokens: serde_json::Map<String, Value> = serde_json::from_str(data!("tokens.json")).unwrap();
    tokens.into_iter().map(|(name, token)| (name, token.as_str().unwrap().to_owned())).collect()
}

fn token(algorithm: &str) -> String {
    tokens().into_iter().find(|(name, _)| name == algorithm).unwrap().1
}

fn secret() -> SymmetricSecurityKey {
    SymmetricSecurityKey::new((0..64).collect::<Vec<u8>>())
}

fn parameters(keys: impl IntoIterator<Item = SecurityKey>) -> TokenValidationParameters {
    TokenValidationParameters {
        valid_issuer: Some("https://login.example.com".into()),
        valid_audience: Some("orders".into()),
        issuer_signing_keys: keys.into_iter().collect(),
        ..Default::default()
    }
}

fn validate(token: &str, parameters: &TokenValidationParameters) -> Result<TokenValidationResult> {
    JsonWebTokenHandler::new().validate_token(token, parameters)
}

#[track_caller]
fn refused(token: &str, parameters: &TokenValidationParameters) -> SecurityTokenError {
    let error: Exception = validate(token, parameters).expect_err("refused");
    error.security_token_error().unwrap_or_else(|| panic!("{error}"))
}

fn sign(payload: Value, key: impl Into<SecurityKey>, algorithm: &str) -> String {
    let Value::Object(claims) = payload else { panic!() };
    let descriptor = SecurityTokenDescriptor {
        claims,
        signing_credentials: Some(SigningCredentials::new(key, algorithm)),
        ..Default::default()
    };
    JsonWebTokenHandler::new().create_token(&descriptor).unwrap()
}

/// Changes the header of a token without changing its signature.
fn with_header(token: &str, header: Value) -> String {
    use base64::Engine;
    let header = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(header.to_string());
    format!("{header}.{}", token.split_once('.').unwrap().1)
}

#[test]
fn accepts_every_algorithm_with_a_key_set() {
    let mut keys = JsonWebKeySet::new(data!("jwks.json")).unwrap().get_signing_keys().to_vec();
    assert_eq!(keys.len(), 4, "the encryption key and the unsupported one are left out");
    keys.push(secret().into());
    let parameters = parameters(keys);
    let tokens = tokens();
    assert_eq!(tokens.len(), 12);
    for (algorithm, token) in tokens {
        let result = validate(&token, &parameters).unwrap_or_else(|error| panic!("{algorithm}: {error}"));
        assert_eq!(result.security_token.alg(), Some(&*algorithm));
        let identity = result.claims_identity;
        assert!(identity.is_authenticated());
        assert_eq!(identity.find_first_value("sub"), Some("42"));
        assert_eq!(identity.find_all("roles").map(Claim::value).collect::<Vec<_>>(), ["a", "b"]);
        let admin = identity.find_first("admin").unwrap();
        assert_eq!((admin.value(), admin.value_type()), ("true", ClaimValueTypes::BOOLEAN));
        assert_eq!(admin.issuer(), "https://login.example.com");
    }
}

#[test]
fn reads_keys_in_pem_and_round_trips() {
    let publics = [data!("rsa.pub.pem"), data!("rsa.old.pub.pem")].map(|pem| RsaSecurityKey::from_pem(pem).unwrap());
    for public in publics {
        validate(&token("RS256"), &parameters([public.clone().into()])).unwrap();
        for pem in [data!("rsa.key.pem"), data!("rsa.old.key.pem")] {
            let private = RsaSecurityKey::from_pem(pem).unwrap();
            for algorithm in ["RS256", "RS384", "RS512", "PS256", "PS384", "PS512"] {
                let token =
                    sign(json!({"iss": "https://login.example.com", "aud": "orders"}), private.clone(), algorithm);
                validate(&token, &parameters([public.clone().into()])).unwrap();
            }
        }
        let error = SigningCredentials::new(public, "RS256");
        let descriptor = SecurityTokenDescriptor { signing_credentials: Some(error), ..Default::default() };
        assert!(JsonWebTokenHandler::new().create_token(&descriptor).unwrap_err().message().contains("no private key"));
    }
    for ((public, private, old), algorithm) in PAIRS.into_iter().zip(["ES256", "ES384", "ES512"]) {
        let public = ECDsaSecurityKey::from_pem(public).unwrap();
        validate(&token(algorithm), &parameters([public.clone().into()])).unwrap();
        for pem in [private, old] {
            let private = ECDsaSecurityKey::from_pem(pem).unwrap();
            let token = sign(json!({"iss": "https://login.example.com", "aud": "orders"}), private, algorithm);
            validate(&token, &parameters([public.clone().into()])).unwrap();
        }
    }
}

#[test]
fn refuses_unusable_keys() {
    let short = RsaSecurityKey::from_pem(data!("rsa1024.pub.pem")).unwrap_err();
    assert!(short.message().contains("1024"), "{short}");
    assert!(RsaSecurityKey::from_pem(PAIRS[0].0).is_err());
    assert!(ECDsaSecurityKey::from_pem(data!("rsa.pub.pem")).is_err());
    assert!(RsaSecurityKey::from_pem("not PEM").is_err());
    for jwk in [
        r#"{"kty":"oct"}"#,
        r#"{"kty":"oct","k":"AAAA","use":"enc"}"#,
        r#"{"kty":"oct","k":"AAAA","key_ops":["encrypt"]}"#,
        r#"{"kty":"EC","crv":"P-256","x":"AA","y":"AA"}"#,
        r#"{"kty":"RSA","n":"AQAB","e":"AQAB"}"#,
        "[]",
        "{}",
    ] {
        assert!(JsonWebKey::new(jwk).is_err(), "{jwk}");
    }
    assert!(JsonWebKeySet::new("{}").is_err());
}

/// The example in RFC 7515, appendix A.1.
#[test]
fn rfc_7515_example() {
    let key =
        r#"{"kty":"oct","k":"AyM1SysPpbyDfgZld3umj1qzKObwVMkoqQ-EstJQLr_T-1qS0gZH75aKtMN3Yj0iPS4hcgUuTwjAzZr1Z9CAow"}"#;
    let token = "eyJ0eXAiOiJKV1QiLA0KICJhbGciOiJIUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let mut parameters = parameters([JsonWebKey::new(key).unwrap().into()]);
    assert_eq!(refused(token, &parameters), SecurityTokenError::Expired, "after its signature was accepted");
    parameters.validate_lifetime = false;
    parameters.validate_audience = false;
    parameters.valid_issuer = Some("joe".into());
    assert_eq!(validate(token, &parameters).unwrap().security_token.issuer(), Some("joe"));
}

#[test]
fn refuses_tampering_and_other_keys() {
    let parameters = parameters([secret().into()]);
    let token = token("HS256");
    validate(&token, &parameters).unwrap();
    let parts: Vec<&str> = token.split('.').collect();
    let other = sign(json!({"iss": "https://login.example.com", "aud": "orders", "admin": 1}), secret(), "HS256");
    let payload = other.split('.').nth(1).unwrap();
    let forged =
        sign(json!({"iss": "https://login.example.com", "aud": "orders"}), SymmetricSecurityKey::new([1; 64]), "HS256");
    for bad in [
        format!("{}.{payload}.{}", parts[0], parts[2]),
        format!("{}.{}.{}", parts[0], parts[1], &parts[2][..parts[2].len() - 3]),
        forged,
    ] {
        assert_eq!(refused(&bad, &parameters), SecurityTokenError::InvalidSignature, "{bad}");
    }
}

#[test]
fn refuses_unsigned_tokens() {
    let parameters = parameters([secret().into()]);
    let token = token("HS256");
    let unsigned = token.rsplit_once('.').unwrap().0;
    for header in [json!({"alg": "none"}), json!({"alg": "None"}), json!({}), json!({"alg": 1}), json!({"alg": ""})] {
        let with_signature = with_header(&token, header.clone());
        assert_eq!(refused(&with_signature, &parameters), SecurityTokenError::InvalidSignature, "{header}");
        let without = with_header(&format!("{unsigned}."), header.clone());
        assert_eq!(refused(&without, &parameters), SecurityTokenError::InvalidSignature, "{header}");
    }
    assert_eq!(refused(&format!("{unsigned}."), &parameters), SecurityTokenError::InvalidSignature);
}

/// A public key is public: it must never work as an HMAC secret.
#[test]
fn refuses_algorithm_confusion() {
    let pem = data!("rsa.pub.pem");
    let claims = json!({"iss": "https://login.example.com", "aud": "orders"});
    let forged = sign(claims.clone(), SymmetricSecurityKey::new(pem), "HS256");
    let public: SecurityKey = RsaSecurityKey::from_pem(pem).unwrap().into();
    assert_eq!(refused(&forged, &parameters([public.clone()])), SecurityTokenError::SignatureKeyNotFound);
    // Also when the token names the key.
    let forged = sign(claims, SymmetricSecurityKey::new(pem).with_key_id("k"), "HS256");
    assert_eq!(refused(&forged, &parameters([public.with_key_id("k")])), SecurityTokenError::InvalidSignature);

    // A JWK's `alg` is binding.
    let jwk = r#"{"kty":"oct","alg":"HS512","k":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8gISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0-Pw"}"#;
    let key: SecurityKey = JsonWebKey::new(jwk).unwrap().into();
    validate(&token("HS512"), &parameters([key.clone()])).unwrap();
    assert_eq!(refused(&token("HS256"), &parameters([key])), SecurityTokenError::SignatureKeyNotFound);
}

#[test]
fn chooses_keys_by_id() {
    let claims = || json!({"iss": "https://login.example.com", "aud": "orders"});
    let (one, two) = (SymmetricSecurityKey::new([1; 32]), SymmetricSecurityKey::new([2; 32]));
    let named = sign(claims(), two.clone().with_key_id("two"), "HS256");
    let keys = |a: &str, b: &str| parameters([one.clone().with_key_id(a).into(), two.clone().with_key_id(b).into()]);
    validate(&named, &keys("one", "two")).unwrap();
    assert_eq!(refused(&named, &keys("two", "one")), SecurityTokenError::InvalidSignature, "only the named key counts");
    validate(&named, &keys("a", "b")).unwrap();
    let mut strict = keys("a", "b");
    strict.try_all_issuer_signing_keys = false;
    assert_eq!(refused(&named, &strict), SecurityTokenError::SignatureKeyNotFound);
    assert_eq!(refused(&named, &parameters([])), SecurityTokenError::SignatureKeyNotFound);
}

#[test]
fn restricts_algorithms_and_types() {
    let mut parameters = parameters([secret().into()]);
    parameters.valid_algorithms = vec!["HS512".into()];
    validate(&token("HS512"), &parameters).unwrap();
    assert_eq!(refused(&token("HS256"), &parameters), SecurityTokenError::InvalidAlgorithm);
    parameters.valid_algorithms.clear();
    assert_eq!(
        refused(&with_header(&token("HS256"), json!({"alg": "HS1"})), &parameters),
        SecurityTokenError::InvalidAlgorithm
    );
    parameters.valid_types = vec!["at+jwt".into()];
    assert_eq!(refused(&token("HS256"), &parameters), SecurityTokenError::InvalidType);
    parameters.valid_types.push("application/JWT".into());
    validate(&token("HS256"), &parameters).unwrap();
}

#[test]
fn refuses_critical_headers() {
    let token = with_header(&token("HS256"), json!({"alg": "HS256", "crit": ["exp"], "exp": 1}));
    assert_eq!(refused(&token, &parameters([secret().into()])), SecurityTokenError::InvalidSignature);
}

#[test]
fn checks_audience_and_issuer() {
    let good = parameters([secret().into()]);
    let check = |payload: Value, change: &dyn Fn(&mut TokenValidationParameters)| {
        let mut parameters = good.clone();
        change(&mut parameters);
        let result = validate(&sign(payload, secret(), "HS256"), &parameters);
        result.err().map(|error| error.security_token_error().unwrap())
    };
    use SecurityTokenError::*;
    let iss = "https://login.example.com";
    let same = |_: &mut TokenValidationParameters| {};
    assert_eq!(check(json!({"iss": iss, "aud": "orders"}), &same), None);
    assert_eq!(check(json!({"iss": iss, "aud": "orders/"}), &same), None);
    let exact = |p: &mut TokenValidationParameters| p.ignore_trailing_slash_when_validating_audience = false;
    assert_eq!(check(json!({"iss": iss, "aud": "orders/"}), &exact), Some(InvalidAudience));
    for audience in
        [json!("Orders"), json!("order"), json!("orders2"), json!(""), json!("/"), json!([]), json!(null), json!(1)]
    {
        assert_eq!(check(json!({"iss": iss, "aud": audience}), &same), Some(InvalidAudience), "{audience}");
    }
    assert_eq!(check(json!({"iss": iss}), &same), Some(InvalidAudience));
    assert_eq!(check(json!({"iss": "https://login.example.com/", "aud": "orders"}), &same), Some(InvalidIssuer));
    assert_eq!(check(json!({"aud": "orders"}), &same), Some(InvalidIssuer));
    assert_eq!(check(json!({"iss": [iss], "aud": "orders"}), &same), Some(InvalidIssuer));

    // Without valid values, nothing is valid; empty ones match nothing.
    let none = |p: &mut TokenValidationParameters| p.valid_audience = None;
    assert_eq!(check(json!({"iss": iss, "aud": "orders"}), &none), Some(InvalidAudience));
    let empty = |p: &mut TokenValidationParameters| p.valid_audience = Some(String::new());
    assert_eq!(check(json!({"iss": iss, "aud": ""}), &empty), Some(InvalidAudience));
    let empty = |p: &mut TokenValidationParameters| p.valid_issuer = Some(String::new());
    assert_eq!(check(json!({"iss": "", "aud": "orders"}), &empty), Some(InvalidIssuer));
    let off = |p: &mut TokenValidationParameters| (p.validate_issuer, p.validate_audience) = (false, false);
    assert_eq!(check(json!({}), &off), None);
}

#[test]
fn refuses_malformed_tokens() {
    let parameters = parameters([secret().into()]);
    let token = token("HS256");
    for bad in ["", "a", "a.b", "a.b.c", "..", "a.b.c.d", "🦀.🦀.🦀", &format!("{token}="), &format!("{token} ")]
    {
        assert_eq!(refused(bad, &parameters), SecurityTokenError::Malformed, "{bad}");
    }
    assert_eq!(refused("a.b.c.d.e", &parameters), SecurityTokenError::DecryptionFailed);
    assert_eq!(refused(&with_header(&token, json!([])), &parameters), SecurityTokenError::Malformed);
    let long = "a".repeat(250 * 1024 + 1);
    assert_eq!(refused(&long, &parameters), SecurityTokenError::Malformed);
}

#[test]
fn refuses_short_secrets() {
    let short = SymmetricSecurityKey::new([1; 31]);
    let descriptor = SecurityTokenDescriptor {
        signing_credentials: Some(SigningCredentials::new(short.clone(), SecurityAlgorithms::HMAC_SHA256)),
        ..Default::default()
    };
    assert!(JsonWebTokenHandler::new().create_token(&descriptor).unwrap_err().message().contains("256"));
    let error = validate(&token("HS256"), &parameters([short.into()])).unwrap_err();
    assert!(error.message().contains("IDX10720"), "{error}");
}

#[test]
fn creates_claims() {
    let subject = ClaimsIdentity::new(
        [
            Claim::new("role", "a"),
            Claim::new("role", "b"),
            Claim::new("level", "3").with_value_type(ClaimValueTypes::INTEGER),
            Claim::new("fake", "x").with_value_type(ClaimValueTypes::INTEGER),
            Claim::new("iss", "someone else"),
        ],
        "",
    );
    let expires = DateTime::from_unix_time_seconds(4_102_444_800).unwrap();
    let descriptor = SecurityTokenDescriptor {
        issuer: Some("me".into()),
        audiences: vec!["x".into(), "y".into()],
        subject: Some(subject),
        expires: Some(expires),
        token_type: Some("at+jwt".into()),
        signing_credentials: Some(SigningCredentials::new(secret().with_key_id("k1"), "HS256")),
        ..Default::default()
    };
    let handler = JsonWebTokenHandler { map_inbound_claims: true, ..Default::default() };
    let encoded = handler.create_token(&descriptor).unwrap();
    let token = handler.read_json_web_token(&encoded).unwrap();
    assert_eq!((token.kid(), token.typ(), token.issuer()), (Some("k1"), Some("at+jwt"), Some("me")));
    assert_eq!(token.audiences().collect::<Vec<_>>(), ["x", "y"]);
    assert_eq!((token.payload()["level"].clone(), token.payload()["fake"].clone()), (json!(3), json!("x")));
    assert_eq!(token.valid_to(), Some(expires));
    assert!(token.issued_at().is_some() && token.valid_from().is_some());
    assert!(!format!("{token:?}").contains(&encoded));

    let mut parameters = parameters([secret().into()]);
    (parameters.valid_issuer, parameters.valid_audience) = (Some("me".into()), Some("y".into()));
    let identity = handler.validate_token(&encoded, &parameters).unwrap().claims_identity;
    assert_eq!(identity.find_all(ClaimTypes::ROLE).count(), 2, "mapped to the default role claim");

    let past = SecurityTokenDescriptor { expires: Some(DateTime::UNIX_EPOCH), ..descriptor };
    assert!(handler.create_token(&past).is_err(), "it would expire before it is valid");
}

#[test]
fn secrets_stay_out_of_debug_output() {
    let key: SecurityKey = SymmetricSecurityKey::new("hunter2").with_key_id("k").into();
    assert_eq!(format!("{key:?}"), "SymmetricSecurityKey, KeyId: 'k'");
}
