//! `JwtBearerConfigureOptions`: the settings of a scheme.

use crate::{JwtBearerOptions, SecurityKey, SymmetricSecurityKey};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rustnet_extensions_configuration_abstractions::{ConfigurationReloadToken, IConfiguration, IConfigurationSection};
use rustnet_extensions_options::{IConfigureOptions, IOptionsChangeTokenSource, IPostConfigureOptions};
use rustnet_extensions_primitives::IChangeToken;
use rustnet_system::{Exception, Result};
use std::sync::Arc;

/// Applies `Authentication:Schemes:{scheme}`.
pub(crate) struct SchemeSettings {
    pub scheme: String,
    pub configuration: Option<Arc<dyn IConfiguration>>,
}

impl IConfigureOptions<JwtBearerOptions> for SchemeSettings {
    fn configure(&self, _options: &mut JwtBearerOptions) -> Result<()> {
        Ok(())
    }

    fn configure_named(&self, name: &str, options: &mut JwtBearerOptions) -> Result<()> {
        let Some(configuration) = self.configuration.as_ref().filter(|_| name == self.scheme) else { return Ok(()) };
        if name.is_empty() {
            return Ok(());
        }
        let section = configuration.get_section(&format!("Authentication:Schemes:{name}"));
        read(&*section, options)
    }
}

impl IOptionsChangeTokenSource<JwtBearerOptions> for SchemeSettings {
    fn name(&self) -> &str {
        &self.scheme
    }

    fn get_change_token(&self) -> Arc<dyn IChangeToken> {
        match &self.configuration {
            Some(configuration) => configuration.get_reload_token(),
            None => Arc::new(ConfigurationReloadToken::new()),
        }
    }
}

fn read(section: &dyn IConfigurationSection, options: &mut JwtBearerOptions) -> Result<()> {
    let text = |key: &str| section.get(key).filter(|value| !value.trim().is_empty());
    let flag = |key: &str, target: &mut bool| -> Result<()> {
        if let Some(value) = text(key) {
            *target = value.trim().to_ascii_lowercase().parse().map_err(|_| {
                Exception::invalid_operation(format!("The setting '{}:{key}' must be true or false.", section.path()))
            })?;
        }
        Ok(())
    };
    let list = |key: &str| {
        let children = section.get_section(key).get_children();
        children.iter().filter_map(|child| child.value()).filter(|value| !value.trim().is_empty()).collect::<Vec<_>>()
    };

    for key in ["Authority", "MetadataAddress"] {
        if text(key).is_some() {
            return Err(Exception::not_supported(format!(
                "The setting '{}:{key}' isn't supported yet. Set the issuer and its signing keys instead.",
                section.path()
            )));
        }
    }
    let parameters = &mut options.token_validation_parameters;
    parameters.valid_issuer = text("ValidIssuer");
    parameters.valid_issuers = list("ValidIssuers");
    parameters.valid_audience = text("ValidAudience");
    parameters.valid_audiences = list("ValidAudiences");
    flag("ValidateIssuer", &mut parameters.validate_issuer)?;
    flag("ValidateAudience", &mut parameters.validate_audience)?;

    for key in section.get_section("SigningKeys").get_children() {
        // A key counts for its issuer only.
        let issuer = key.get("Issuer").filter(|issuer| !issuer.is_empty());
        let mut issuers = parameters.valid_issuer.iter().chain(&parameters.valid_issuers);
        if issuer.is_some_and(|issuer| !issuers.any(|valid| *valid == issuer)) {
            continue;
        }
        let Some(value) = key.get("Value").filter(|value| !value.is_empty()) else { continue };
        // Without the value or the error, which could show it.
        let value = STANDARD.decode(value.trim()).map_err(|_| {
            Exception::invalid_operation(format!("The setting '{}:Value' must be a key in base64.", key.path()))
        })?;
        let mut signing_key: SecurityKey = SymmetricSecurityKey::new(value).into();
        if let Some(id) = key.get("Id").filter(|id| !id.is_empty()) {
            signing_key = signing_key.with_key_id(id);
        }
        parameters.issuer_signing_keys.push(signing_key);
    }

    flag("MapInboundClaims", &mut options.map_inbound_claims)?;
    flag("SaveToken", &mut options.save_token)?;
    flag("IncludeErrorDetails", &mut options.include_error_details)?;
    if let Some(challenge) = text("Challenge") {
        options.challenge = challenge;
    }
    Ok(())
}

/// `JwtBearerPostConfigureOptions`
pub(crate) struct UseAudience;

impl IPostConfigureOptions<JwtBearerOptions> for UseAudience {
    fn post_configure(&self, _name: &str, options: &mut JwtBearerOptions) -> Result<()> {
        let valid = &mut options.token_validation_parameters.valid_audience;
        if valid.as_deref().unwrap_or_default().is_empty() {
            valid.clone_from(&options.audience);
        }
        Ok(())
    }
}
