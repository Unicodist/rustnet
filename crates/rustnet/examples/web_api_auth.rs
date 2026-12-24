//! A web API with users and permissions:
//! `cargo run --example web_api_auth --features aspnetcore-jwt-bearer`, then
//!
//! ```sh
//! curl -i localhost:5000/me                                  # 401
//! TOKEN=$(curl -s localhost:5000/login --json '{"name":"ada","password":"demo"}')
//! curl localhost:5000/me -H "Authorization: Bearer $TOKEN"
//! curl -X DELETE localhost:5000/orders/7 -H "Authorization: Bearer $TOKEN"
//! ```
//!
//! Ada may delete orders; log in as `bob` to be forbidden.

use rustnet::microsoft::identity_model::json_web_tokens::JsonWebTokenHandler;
use rustnet::microsoft::identity_model::tokens::{
    SecurityAlgorithms, SecurityTokenDescriptor, SigningCredentials, SymmetricSecurityKey,
};
use rustnet::prelude::*;
use serde::Deserialize;

const ISSUER: &str = "web_api_auth";

#[derive(Deserialize)]
struct Login {
    name: String,
    password: String,
}

/// The role of a user. A real application keeps users in a database, with
/// hashes of their passwords.
fn sign_in(login: &Login) -> Option<&'static str> {
    match (login.name.as_str(), login.password.as_str()) {
        ("ada", "demo") => Some("admin"),
        ("bob", "demo") => Some("clerk"),
        _ => None,
    }
}

fn main() -> Result<()> {
    // A new key for each run. A real application reads it from a secret
    // setting: see `add_jwt_bearer`.
    let key = SymmetricSecurityKey::new([Guid::new_guid(), Guid::new_guid()].map(|id| id.to_byte_array()).concat());

    let mut builder = WebApplication::create_builder_with_args(std::env::args().skip(1));
    let validation_key = key.clone();
    builder.authentication().add_jwt_bearer_with(move |options| {
        options.audience = Some(ISSUER.into());
        options.token_validation_parameters.valid_issuer = Some(ISSUER.into());
        options.token_validation_parameters.issuer_signing_key = Some(validation_key.clone().into());
    });
    builder.services.add_authorization_with(|options| {
        options.add_policy("CanDelete", |policy| policy.require_role(["admin"]));
        // Endpoints are private unless they say otherwise.
        options.set_fallback_policy(|policy| policy.require_authenticated_user());
    });
    let app = builder.build()?;

    app.map_post("/login", move |FromBody(login): FromBody<Login>| {
        let Some(role) = sign_in(&login) else { return Ok(Results::unauthorized()) };
        let token = JsonWebTokenHandler::new().create_token(&SecurityTokenDescriptor {
            issuer: Some(ISSUER.into()),
            audience: Some(ISSUER.into()),
            subject: Some(ClaimsIdentity::new([Claim::new("unique_name", login.name), Claim::new("role", role)], "")),
            signing_credentials: Some(SigningCredentials::new(key.clone(), SecurityAlgorithms::HMAC_SHA256)),
            ..Default::default()
        })?;
        Result::Ok(Results::text(token))
    })
    .allow_anonymous();

    app.map_get("/me", |user: ClaimsPrincipal| format!("Hello {}!", user.name().unwrap_or("stranger")));

    let orders = app.map_group("/orders");
    orders.map_get("/{id:int}", |FromRoute(id): FromRoute<u32>| format!("Order {id}"));
    orders
        .map_delete("/{id:int}", |FromRoute(id): FromRoute<u32>| format!("Order {id} deleted"))
        .require_authorization_policy("CanDelete");

    app.run()
}
