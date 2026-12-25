//! `JwtBearerExtensions`

use crate::configuration::{SchemeSettings, UseAudience};
use crate::{JwtBearerDefaults, JwtBearerHandler, JwtBearerOptions};
use rustnet_aspnetcore_authentication::AuthenticationBuilder;
use rustnet_extensions_configuration_abstractions::IConfiguration;
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceProviderExt};
use rustnet_extensions_options::{IConfigureOptions, IOptionsChangeTokenSource, IPostConfigureOptions};
use rustnet_system::Result;
use std::sync::Arc;

/// `JwtBearerExtensions`
pub trait JwtBearerExtensions: Sized {
    /// `AddJwtBearer()`: adds the scheme `Bearer`, with the settings of
    /// `Authentication:Schemes:Bearer`.
    fn add_jwt_bearer(self) -> Self {
        self.add_jwt_bearer_with(|_| {})
    }

    /// `AddJwtBearer(options => ...)`: `configure` can change what the
    /// settings say.
    fn add_jwt_bearer_with(self, configure: impl Fn(&mut JwtBearerOptions) + Send + Sync + 'static) -> Self {
        self.add_jwt_bearer_scheme(JwtBearerDefaults::AUTHENTICATION_SCHEME, configure)
    }

    /// `AddJwtBearer(authenticationScheme, options => ...)`: adds a scheme
    /// of another name, for example for a second issuer.
    fn add_jwt_bearer_scheme(
        self,
        authentication_scheme: impl Into<String>,
        configure: impl Fn(&mut JwtBearerOptions) + Send + Sync + 'static,
    ) -> Self;
}

impl JwtBearerExtensions for AuthenticationBuilder<'_> {
    fn add_jwt_bearer_scheme(
        mut self,
        authentication_scheme: impl Into<String>,
        configure: impl Fn(&mut JwtBearerOptions) + Send + Sync + 'static,
    ) -> Self {
        let scheme = authentication_scheme.into();
        let settings = {
            let scheme = scheme.clone();
            move |services: &dyn IServiceProvider| -> Result<Arc<SchemeSettings>> {
                let configuration = services.get_service::<dyn IConfiguration>()?;
                Ok(Arc::new(SchemeSettings { scheme: scheme.clone(), configuration }))
            }
        };
        let services = self.services();
        let changes = settings.clone();
        services.add_singleton_factory::<dyn IConfigureOptions<JwtBearerOptions>, _>(move |sp| Ok(settings(sp)?));
        services
            .add_singleton_factory::<dyn IOptionsChangeTokenSource<JwtBearerOptions>, _>(move |sp| Ok(changes(sp)?));
        services.add_singleton_instance::<dyn IPostConfigureOptions<JwtBearerOptions>>(Arc::new(UseAudience));
        self.add_scheme::<JwtBearerHandler>(scheme, configure)
    }
}
