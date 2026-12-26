//! `JwtBearerHandler`

use crate::events::ChallengeDetails;
use crate::{
    AuthenticationFailedContext, ForbiddenContext, JsonWebTokenHandler, JwtBearerChallengeContext, JwtBearerOptions,
    MessageReceivedContext, SecurityTokenError, SecurityTokenExceptionExt, TokenValidatedContext,
};
use rustnet_aspnetcore_authentication::events::raise;
use rustnet_aspnetcore_authentication::{
    AuthenticateResult, AuthenticationHandler, AuthenticationHandlerContext, AuthenticationProperties,
    AuthenticationSchemeOptions, AuthenticationTicket,
};
use rustnet_aspnetcore_http::StatusCodes;
use rustnet_extensions_dependency_injection_abstractions::Injectable;
use rustnet_extensions_logging_abstractions::{log_debug, log_information};
use rustnet_security_claims::ClaimsPrincipal;
use rustnet_system::{DateTimeOffset, Exception, Result};

/// `JwtBearerHandler`: the scheme's handler. Added by
/// [`add_jwt_bearer`](crate::JwtBearerExtensions::add_jwt_bearer).
#[derive(Debug, Injectable)]
pub struct JwtBearerHandler {}

type Context = AuthenticationHandlerContext<JwtBearerOptions>;

impl AuthenticationHandler for JwtBearerHandler {
    type Options = JwtBearerOptions;

    fn scheme_options(options: &JwtBearerOptions) -> Option<&AuthenticationSchemeOptions> {
        Some(options)
    }

    async fn handle_authenticate_async(&self, context: &Context) -> Result<AuthenticateResult> {
        let options = context.options();
        let received = MessageReceivedContext::new(context);
        raise(&options.events.message_received, received.clone()).await?;
        if let Some(result) = received.take_result() {
            return Ok(result);
        }
        let Some(token) = received.token().filter(|token| !token.is_empty()).or_else(|| bearer_token(context)) else {
            return Ok(AuthenticateResult::no_result());
        };

        let handler = JsonWebTokenHandler { map_inbound_claims: options.map_inbound_claims, ..Default::default() };
        let validated = match handler.validate_token(&token, &options.token_validation_parameters) {
            Ok(validated) => validated,
            Err(error) => {
                log_information!(
                    context.logger(),
                    event_id = 1,
                    "Failed to validate the token. {Reason}",
                    error.message()
                );
                let failed = AuthenticationFailedContext::new(context, error.clone());
                raise(&options.events.authentication_failed, failed.clone()).await?;
                return Ok(failed.take_result().unwrap_or_else(|| AuthenticateResult::fail(error)));
            }
        };
        log_debug!(context.logger(), event_id = 2, "Successfully validated the token.");

        let principal = ClaimsPrincipal::new(validated.claims_identity);
        let event = TokenValidatedContext::new(context, principal, validated.security_token);
        raise(&options.events.token_validated, event.clone()).await?;
        if let Some(result) = event.take_result() {
            return Ok(result);
        }
        let mut properties = AuthenticationProperties::new();
        properties.issued_utc = event.security_token().valid_from().and_then(|time| DateTimeOffset::new(time).ok());
        properties.expires_utc = event.security_token().valid_to().and_then(|time| DateTimeOffset::new(time).ok());
        if options.save_token {
            properties.store_tokens([("access_token", token)]);
        }
        let ticket = AuthenticationTicket::with_properties(event.principal(), properties, context.scheme().name());
        Ok(AuthenticateResult::success(ticket))
    }

    async fn handle_challenge_async(&self, context: &Context, _properties: &AuthenticationProperties) -> Result<()> {
        let options = context.options();
        let failure = context.authenticate_result().and_then(AuthenticateResult::failure).cloned();
        let mut details = ChallengeDetails::default();
        // Not without a token: then nothing is wrong with it.
        if let Some(failure) = failure.as_ref().filter(|_| options.include_error_details) {
            details.error = Some("invalid_token".to_owned());
            details.error_description = describe(failure);
        }
        let event = JwtBearerChallengeContext::new(context, failure, details);
        raise(&options.events.challenge, event.clone()).await?;
        let details = event.details();
        if details.handled {
            return Ok(());
        }
        let response = context.http_context().response();
        response.set_status_code(StatusCodes::STATUS_401_UNAUTHORIZED)?;
        response.headers().append("WWW-Authenticate", &www_authenticate(&options.challenge, &details))
    }

    async fn handle_forbidden_async(&self, context: &Context, _properties: &AuthenticationProperties) -> Result<()> {
        context.http_context().response().set_status_code(StatusCodes::STATUS_403_FORBIDDEN)?;
        raise(&context.options().events.forbidden, ForbiddenContext::new(context)).await
    }
}

/// The token in `Authorization: Bearer <token>`.
fn bearer_token(context: &Context) -> Option<String> {
    let header = context.http_context().request().headers().get("Authorization")?;
    let (scheme, token) = header.split_at_checked("Bearer ".len())?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("Bearer ") && !token.is_empty()).then(|| token.to_owned())
}

/// `CreateErrorDescription`: what the caller may know.
fn describe(failure: &Exception) -> Option<String> {
    let data = |name: &str| {
        let value = failure.data().iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
        value.filter(|value| !value.is_empty()).unwrap_or("(null)")
    };
    Some(match failure.security_token_error()? {
        SecurityTokenError::InvalidAudience => format!("The audience '{}' is invalid", data("InvalidAudience")),
        SecurityTokenError::InvalidIssuer => format!("The issuer '{}' is invalid", data("InvalidIssuer")),
        SecurityTokenError::NoExpiration => "The token has no expiration".to_owned(),
        SecurityTokenError::InvalidLifetime => {
            format!("The token lifetime is invalid; NotBefore: '{}', Expires: '{}'", data("NotBefore"), data("Expires"))
        }
        SecurityTokenError::NotYetValid => format!("The token is not valid before '{}'", data("NotBefore")),
        SecurityTokenError::Expired => format!("The token expired at '{}'", data("Expires")),
        SecurityTokenError::SignatureKeyNotFound => "The signature key was not found".to_owned(),
        SecurityTokenError::InvalidSignature => "The signature is invalid".to_owned(),
        _ => return None,
    })
}

fn www_authenticate(challenge: &str, details: &ChallengeDetails) -> String {
    let mut header = challenge.to_owned();
    // "Bearer realm=..." already has a parameter.
    let mut separator = if challenge.contains(' ') { ", " } else { " " };
    for (name, value) in [
        ("error", &details.error),
        ("error_description", &details.error_description),
        ("error_uri", &details.error_uri),
    ] {
        if let Some(value) = value.as_deref().filter(|value| !value.is_empty()) {
            header.push_str(separator);
            header.push_str(name);
            header.push_str("=\"");
            header.extend(value.chars().take(MAX_VALUE_LENGTH).map(allowed));
            header.push('"');
            separator = ", ";
        }
    }
    header
}

/// The issuer and audience in a description come from the token.
const MAX_VALUE_LENGTH: usize = 512;

/// RFC 6750: visible ASCII and spaces, without quotes and backslashes.
fn allowed(character: char) -> char {
    match character {
        '"' | '\\' => '\'',
        ' '..='~' => character,
        _ => '?',
    }
}
