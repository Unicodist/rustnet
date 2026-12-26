//! What authentication and authorization add to a request, over loopback on
//! one keep-alive connection: `cargo bench -p rustnet --features
//! aspnetcore-jwt-bearer --bench aspnetcore_auth`.

use criterion::{Criterion, criterion_group, criterion_main};
use rustnet::microsoft::asp_net_core::authentication::AuthenticationOptions;
use rustnet::microsoft::identity_model::json_web_tokens::JsonWebTokenHandler;
use rustnet::microsoft::identity_model::tokens::{
    SecurityAlgorithms, SecurityTokenDescriptor, SigningCredentials, SymmetricSecurityKey,
};
use rustnet::prelude::*;
use std::net::{Ipv4Addr, SocketAddr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::runtime::Runtime;

const SECRET: [u8; 32] = [7; 32];

async fn start(auth: bool) -> (WebApplication, SocketAddr) {
    let mut builder = WebApplication::create_builder();
    builder.logging().clear_providers();
    builder.web_host().configure_kestrel(|options| {
        options.listen(Ipv4Addr::LOCALHOST, 0);
    });
    if auth {
        builder.authentication().add_jwt_bearer_with(|options| {
            options.audience = Some("bench".into());
            options.token_validation_parameters.valid_issuer = Some("bench".into());
            options.token_validation_parameters.issuer_signing_key = Some(SymmetricSecurityKey::new(SECRET).into());
        });
        builder.services.add_data_protection().use_ephemeral_data_protection_provider();
        builder.authentication().add_cookie_with(|options| {
            // Compared with a token, which isn't renewed either.
            options.sliding_expiration = false;
        });
        builder.services.configure::<AuthenticationOptions>(|options| options.default_scheme = Some("Bearer".into()));
        builder.services.add_authorization();
    }
    let app = builder.build().unwrap();
    app.map_get("/open", || "Hello, World!");
    if auth {
        app.map_get("/role", || "Hello, World!")
            .require_authorization_with(|policy| policy.require_authenticated_user().require_role(["admin"]));
        app.map_get("/cookie", || "Hello, World!").require_authorization_with(|policy| {
            policy.add_authentication_schemes(["Cookies"]).require_role(["admin"])
        });
        app.map_get("/sign-in", |context: HttpContext| async move {
            let claims = [Claim::new(ClaimTypes::NAME, "Ada"), Claim::new(ClaimTypes::ROLE, "admin")];
            let user = ClaimsIdentity::new(claims, "Cookies");
            context.sign_in_async_with(Some("Cookies"), user, AuthenticationProperties::new()).await
        });
    }
    app.start_async().await.unwrap();
    let address = app.urls().to_vec()[0].strip_prefix("http://").unwrap().parse().unwrap();
    (app, address)
}

/// The `name=value` of the cookie that signs a user in.
async fn cookie(address: SocketAddr) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let request = b"GET /sign-in HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    stream.write_all(request).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let line = response.lines().find_map(|line| line.strip_prefix("set-cookie: ")).unwrap();
    line.split(';').next().unwrap().to_owned()
}

fn token() -> String {
    let claims = [Claim::new("sub", "42"), Claim::new("unique_name", "Ada"), Claim::new("role", "admin")];
    let key = SymmetricSecurityKey::new(SECRET);
    let descriptor = SecurityTokenDescriptor {
        issuer: Some("bench".into()),
        audience: Some("bench".into()),
        subject: Some(ClaimsIdentity::new(claims, "")),
        signing_credentials: Some(SigningCredentials::new(key, SecurityAlgorithms::HMAC_SHA256)),
        ..Default::default()
    };
    JsonWebTokenHandler::new().create_token(&descriptor).unwrap()
}

fn requests(c: &mut Criterion) {
    let runtime = Runtime::new().unwrap();
    let (_plain, plain) = runtime.block_on(start(false));
    let (_auth, auth) = runtime.block_on(start(true));
    let bearer = format!("Authorization: Bearer {}\r\n", token());
    let cookie = format!("Cookie: {}\r\n", runtime.block_on(cookie(auth)));
    let mut group = c.benchmark_group("web/auth");
    for (name, address, path, header) in [
        ("without", plain, "/open", ""),
        ("anonymous", auth, "/open", ""),
        ("jwt_and_role", auth, "/role", bearer.as_str()),
        ("cookie_and_role", auth, "/cookie", cookie.as_str()),
    ] {
        let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n{header}\r\n");
        let mut stream = runtime.block_on(TcpStream::connect(address)).unwrap();
        stream.set_nodelay(true).unwrap();
        let mut buffer = vec![0; 4096];
        group.bench_function(name, |b| {
            b.iter(|| {
                runtime.block_on(async {
                    stream.write_all(request.as_bytes()).await.unwrap();
                    let mut size = 0;
                    // The end of the body, with a declared length or in chunks.
                    while !buffer[..size].ends_with(b"World!") && !buffer[..size].ends_with(b"0\r\n\r\n") {
                        size += stream.read(&mut buffer[size..]).await.unwrap();
                    }
                    assert!(buffer.starts_with(b"HTTP/1.1 200"));
                });
            });
        });
    }
    group.finish();
}

criterion_group!(benches, requests);
criterion_main!(benches);
