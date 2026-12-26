//! Registration, middleware, and extensions of `HttpContext` and `Results`.

use crate::options::{AddScheme, ReadDefaultScheme};
use crate::policy_scheme::{PolicySchemeHandler, PolicySchemeOptions};
use crate::{
    AuthenticateResult, AuthenticationFeature, AuthenticationHandler, AuthenticationOptions, AuthenticationProperties,
    AuthenticationScheme, AuthenticationSchemeProvider, AuthenticationService,
};
use rustnet_aspnetcore_data_protection::DataProtectionServiceCollectionExtensions;
use rustnet_aspnetcore_http::{
    ClaimsPrincipal, HttpContext, HttpResult, IApplicationBuilder, RequestDelegate, Results,
};
use rustnet_extensions_configuration_abstractions::IConfiguration;
use rustnet_extensions_dependency_injection_abstractions::{Injectable, ServiceCollection, ServiceProviderExt};
use rustnet_extensions_options::{IConfigureOptions, OptionsServiceCollectionExtensions};
use rustnet_system::{Exception, Result};
use std::fmt;
use std::future::Future;
use std::sync::Arc;

/// `AuthenticationServiceCollectionExtensions`
pub trait AuthenticationServiceCollectionExtensions {
    /// `AddAuthentication()`: registers the authentication services, and
    /// Data Protection. Add schemes to the builder it returns.
    fn add_authentication(&mut self) -> AuthenticationBuilder<'_>;

    /// `AddAuthentication(defaultScheme)`
    fn add_authentication_with_scheme(&mut self, default_scheme: impl Into<String>) -> AuthenticationBuilder<'_>;

    /// `AddAuthentication(options => ...)`
    fn add_authentication_with(
        &mut self,
        configure: impl Fn(&mut AuthenticationOptions) + Send + Sync + 'static,
    ) -> AuthenticationBuilder<'_>;
}

impl AuthenticationServiceCollectionExtensions for ServiceCollection {
    fn add_authentication(&mut self) -> AuthenticationBuilder<'_> {
        if !self.contains::<AuthenticationSchemeProvider>() {
            self.add_data_protection();
            self.add_options::<AuthenticationOptions>();
            self.add_transient_factory::<dyn IConfigureOptions<AuthenticationOptions>, _>(|sp| {
                Ok(Arc::new(ReadDefaultScheme(sp.get_service::<dyn IConfiguration>()?)))
            });
            self.add_singleton_factory::<AuthenticationSchemeProvider, _>(|sp| {
                Ok(Arc::new(AuthenticationSchemeProvider::new(sp.get_required_service()?)))
            });
            self.add_singleton_factory::<AuthenticationService, _>(|sp| {
                Ok(Arc::new(AuthenticationService::new(sp.get_required_service()?)))
            });
        }
        AuthenticationBuilder { services: self }
    }

    fn add_authentication_with_scheme(&mut self, default_scheme: impl Into<String>) -> AuthenticationBuilder<'_> {
        let default_scheme = default_scheme.into();
        self.add_authentication_with(move |options| options.default_scheme = Some(default_scheme.clone()))
    }

    fn add_authentication_with(
        &mut self,
        configure: impl Fn(&mut AuthenticationOptions) + Send + Sync + 'static,
    ) -> AuthenticationBuilder<'_> {
        self.add_authentication();
        self.configure::<AuthenticationOptions>(configure);
        AuthenticationBuilder { services: self }
    }
}

/// `AuthenticationBuilder`: adds authentication schemes.
pub struct AuthenticationBuilder<'a> {
    services: &'a mut ServiceCollection,
}

impl AuthenticationBuilder<'_> {
    /// `Services`
    pub fn services(&mut self) -> &mut ServiceCollection {
        self.services
    }

    /// `AddScheme<TOptions, THandler>(authenticationScheme, configureOptions)`.
    /// Two schemes can use one handler; each has its own options. A name
    /// that is taken makes authentication fail.
    pub fn add_scheme<H: AuthenticationHandler + Injectable>(
        self,
        name: impl Into<String>,
        configure: impl Fn(&mut H::Options) + Send + Sync + 'static,
    ) -> Self {
        let name = name.into();
        self.services.add_options_named::<H::Options>(name.as_str()).configure(configure);
        let scheme = Arc::new(AuthenticationScheme::new::<H>(name));
        self.services
            .add_singleton_instance::<dyn IConfigureOptions<AuthenticationOptions>>(Arc::new(AddScheme(scheme)));
        self
    }

    /// `AddPolicyScheme(authenticationScheme, displayName, configureOptions)`:
    /// a scheme that only forwards to others.
    ///
    /// ```
    /// use rustnet_aspnetcore_authentication::AuthenticationServiceCollectionExtensions;
    /// use rustnet_extensions_dependency_injection_abstractions::ServiceCollection;
    ///
    /// // Browsers sign in with a cookie, programs send a token.
    /// fn configure(services: &mut ServiceCollection) {
    ///     services.add_authentication_with_scheme("CookieOrToken").add_policy_scheme("CookieOrToken", |options| {
    ///         options.set_forward_default_selector(|context| {
    ///             let token = context.request().headers().contains_key("Authorization");
    ///             Some(if token { "Bearer" } else { "Cookies" }.to_owned())
    ///         });
    ///     }); // and .add_cookie() and .add_jwt_bearer()
    /// }
    /// ```
    pub fn add_policy_scheme(
        self,
        name: impl Into<String>,
        configure: impl Fn(&mut PolicySchemeOptions) + Send + Sync + 'static,
    ) -> Self {
        self.add_scheme::<PolicySchemeHandler>(name, configure)
    }
}

impl fmt::Debug for AuthenticationBuilder<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AuthenticationBuilder")
    }
}

/// The builder property that says `use_authentication` was called.
#[doc(hidden)]
#[derive(Debug)]
pub struct AuthenticationAdded;

/// `AuthAppBuilderExtensions`
pub trait AuthAppBuilderExtensions: IApplicationBuilder {
    /// `UseAuthentication()`: authenticates each request with the default
    /// scheme and sets `context.user()`. A request without credentials, or
    /// with bad ones, goes on with an anonymous user.
    ///
    /// `WebApplication` adds this by itself, after routing, once
    /// `add_authentication` was called. Call it to choose the place: after
    /// `use_path_base`, or redirects and cookies leave out the base path, as
    /// in .NET.
    fn use_authentication(&self) -> &Self {
        let builder = self.application_builder();
        builder.set_property(Arc::new(AuthenticationAdded));
        builder.add(Box::new(|next, services| {
            let service = services.get_service::<AuthenticationService>()?.ok_or_else(not_registered)?;
            let schemes = services.get_required_service::<AuthenticationSchemeProvider>()?;
            // Reports configuration mistakes when the application starts.
            let default = schemes.get_default_authenticate_scheme()?;
            Ok(RequestDelegate::new(move |context| {
                let (next, service, default) = (next.clone(), service.clone(), default.clone());
                async move {
                    let (path, path_base) = (context.request().path(), context.request().path_base());
                    context
                        .features()
                        .set(AuthenticationFeature { original_path: path, original_path_base: path_base });
                    if let Some(scheme) = &default {
                        let result = service.authenticate_async(&context, Some(scheme)).await?;
                        if let Some(user) = result.principal() {
                            context.set_user(user.clone());
                        }
                    }
                    next.invoke(context).await
                }
            }))
        }));
        self
    }
}

impl<T: IApplicationBuilder + ?Sized> AuthAppBuilderExtensions for T {}

fn not_registered() -> Exception {
    Exception::invalid_operation(
        "Unable to find the required authentication services. Please add them by calling \
         'services.add_authentication()'.",
    )
}

fn service(context: &HttpContext) -> Result<Arc<AuthenticationService>> {
    context.request_services().get_service::<AuthenticationService>()?.ok_or_else(not_registered)
}

/// `AuthenticationHttpContextExtensions`
pub trait AuthenticationHttpContextExtensions {
    /// `AuthenticateAsync()`: authenticates with the default scheme. Doesn't
    /// change `context.user()`.
    fn authenticate_async(&self) -> impl Future<Output = Result<AuthenticateResult>> + Send;

    /// `AuthenticateAsync(scheme)`
    fn authenticate_async_with_scheme(&self, scheme: &str) -> impl Future<Output = Result<AuthenticateResult>> + Send;

    /// `ChallengeAsync()`: asks the user to sign in, with the default
    /// scheme: a 401 response, for most.
    fn challenge_async(&self) -> impl Future<Output = Result<()>> + Send;

    /// `ChallengeAsync(scheme, properties)`
    fn challenge_async_with(
        &self,
        scheme: Option<&str>,
        properties: &AuthenticationProperties,
    ) -> impl Future<Output = Result<()>> + Send;

    /// `ForbidAsync()`: tells the user they lack permission, with the
    /// default scheme: a 403 response, for most.
    fn forbid_async(&self) -> impl Future<Output = Result<()>> + Send;

    /// `ForbidAsync(scheme, properties)`
    fn forbid_async_with(
        &self,
        scheme: Option<&str>,
        properties: &AuthenticationProperties,
    ) -> impl Future<Output = Result<()>> + Send;

    /// `SignInAsync(principal)`: remembers the user for the client's next
    /// requests, with the default scheme, such as cookies. This request's
    /// `context.user()` stays as it is.
    ///
    /// ```
    /// use rustnet_aspnetcore_authentication::AuthenticationHttpContextExtensions;
    /// use rustnet_aspnetcore_http::{Claim, ClaimTypes, ClaimsIdentity, HttpContext};
    ///
    /// // Once the password was checked:
    /// async fn sign_in(context: &HttpContext, name: &str) -> rustnet_system::Result<()> {
    ///     context.sign_in_async(ClaimsIdentity::new([Claim::new(ClaimTypes::NAME, name)], "Password")).await
    /// }
    /// ```
    fn sign_in_async(&self, principal: impl Into<ClaimsPrincipal> + Send) -> impl Future<Output = Result<()>> + Send;

    /// `SignInAsync(scheme, principal, properties)`
    fn sign_in_async_with(
        &self,
        scheme: Option<&str>,
        principal: impl Into<ClaimsPrincipal> + Send,
        properties: AuthenticationProperties,
    ) -> impl Future<Output = Result<()>> + Send;

    /// `SignOutAsync()`: forgets the user, with the default scheme.
    fn sign_out_async(&self) -> impl Future<Output = Result<()>> + Send;

    /// `SignOutAsync(scheme, properties)`
    fn sign_out_async_with(
        &self,
        scheme: Option<&str>,
        properties: &AuthenticationProperties,
    ) -> impl Future<Output = Result<()>> + Send;

    /// `GetTokenAsync(tokenName)`: a token the default scheme saved, such as
    /// `access_token`.
    fn get_token_async(&self, name: &str) -> impl Future<Output = Result<Option<String>>> + Send;
}

impl AuthenticationHttpContextExtensions for HttpContext {
    async fn authenticate_async(&self) -> Result<AuthenticateResult> {
        service(self)?.authenticate_async(self, None).await
    }

    async fn authenticate_async_with_scheme(&self, scheme: &str) -> Result<AuthenticateResult> {
        service(self)?.authenticate_async(self, Some(scheme)).await
    }

    async fn challenge_async(&self) -> Result<()> {
        self.challenge_async_with(None, &AuthenticationProperties::new()).await
    }

    async fn challenge_async_with(&self, scheme: Option<&str>, properties: &AuthenticationProperties) -> Result<()> {
        service(self)?.challenge_async(self, scheme, properties).await
    }

    async fn forbid_async(&self) -> Result<()> {
        self.forbid_async_with(None, &AuthenticationProperties::new()).await
    }

    async fn forbid_async_with(&self, scheme: Option<&str>, properties: &AuthenticationProperties) -> Result<()> {
        service(self)?.forbid_async(self, scheme, properties).await
    }

    async fn sign_in_async(&self, principal: impl Into<ClaimsPrincipal> + Send) -> Result<()> {
        self.sign_in_async_with(None, principal, AuthenticationProperties::new()).await
    }

    async fn sign_in_async_with(
        &self,
        scheme: Option<&str>,
        principal: impl Into<ClaimsPrincipal> + Send,
        properties: AuthenticationProperties,
    ) -> Result<()> {
        service(self)?.sign_in_async(self, scheme, principal.into(), properties).await
    }

    async fn sign_out_async(&self) -> Result<()> {
        self.sign_out_async_with(None, &AuthenticationProperties::new()).await
    }

    async fn sign_out_async_with(&self, scheme: Option<&str>, properties: &AuthenticationProperties) -> Result<()> {
        service(self)?.sign_out_async(self, scheme, properties).await
    }

    async fn get_token_async(&self, name: &str) -> Result<Option<String>> {
        let result = self.authenticate_async().await?;
        Ok(result.properties().and_then(|properties| properties.get_token_value(name)).map(str::to_owned))
    }
}

/// `Results.Challenge`, `Forbid`, `SignIn` and `SignOut`, as further
/// functions of [`Results`]:
///
/// ```
/// use rustnet_aspnetcore_authentication::AuthenticationResultsExtensions;
/// use rustnet_aspnetcore_http::{ClaimsPrincipal, HttpResult, Results};
///
/// async fn delete_order(user: ClaimsPrincipal) -> HttpResult {
///     if !user.is_in_role("admin") {
///         return Results::forbid();
///     }
///     Results::no_content()
/// }
/// ```
pub trait AuthenticationResultsExtensions {
    /// `Results.Challenge()`: asks the user to sign in, with the default
    /// scheme.
    fn challenge() -> HttpResult {
        Self::challenge_with::<&str>(AuthenticationProperties::new(), [])
    }

    /// `Results.Challenge(properties, authenticationSchemes)`
    fn challenge_with<S: Into<String>>(
        properties: AuthenticationProperties,
        schemes: impl IntoIterator<Item = S>,
    ) -> HttpResult {
        let schemes: Vec<String> = schemes.into_iter().map(Into::into).collect();
        HttpResult::new(move |context| async move {
            let schemes = if schemes.is_empty() { vec![None] } else { schemes.into_iter().map(Some).collect() };
            for scheme in schemes {
                context.challenge_async_with(scheme.as_deref(), &properties).await?;
            }
            Ok(())
        })
    }

    /// `Results.Forbid()`: tells the user they lack permission, with the
    /// default scheme.
    fn forbid() -> HttpResult {
        Self::forbid_with::<&str>(AuthenticationProperties::new(), [])
    }

    /// `Results.Forbid(properties, authenticationSchemes)`
    fn forbid_with<S: Into<String>>(
        properties: AuthenticationProperties,
        schemes: impl IntoIterator<Item = S>,
    ) -> HttpResult {
        let schemes: Vec<String> = schemes.into_iter().map(Into::into).collect();
        HttpResult::new(move |context| async move {
            let schemes = if schemes.is_empty() { vec![None] } else { schemes.into_iter().map(Some).collect() };
            for scheme in schemes {
                context.forbid_async_with(scheme.as_deref(), &properties).await?;
            }
            Ok(())
        })
    }

    /// `Results.SignIn(principal)`: signs the user in with the default
    /// scheme.
    fn sign_in(principal: impl Into<ClaimsPrincipal>) -> HttpResult {
        Self::sign_in_with(principal, AuthenticationProperties::new(), None)
    }

    /// `Results.SignIn(principal, properties, authenticationScheme)`:
    ///
    /// ```
    /// use rustnet_aspnetcore_authentication::{AuthenticationProperties, AuthenticationResultsExtensions};
    /// use rustnet_aspnetcore_http::{ClaimsIdentity, HttpResult, Results};
    ///
    /// fn signed_in(identity: ClaimsIdentity) -> HttpResult {
    ///     let mut properties = AuthenticationProperties::new();
    ///     properties.is_persistent = true; // "remember me"
    ///     properties.redirect_uri = Some("/account".into());
    ///     Results::sign_in_with(identity, properties, None)
    /// }
    /// ```
    fn sign_in_with(
        principal: impl Into<ClaimsPrincipal>,
        properties: AuthenticationProperties,
        scheme: Option<&str>,
    ) -> HttpResult {
        let (principal, scheme) = (principal.into(), scheme.map(str::to_owned));
        HttpResult::new(move |context| async move {
            context.sign_in_async_with(scheme.as_deref(), principal, properties).await
        })
    }

    /// `Results.SignOut()`: signs the user out with the default scheme.
    fn sign_out() -> HttpResult {
        Self::sign_out_with::<&str>(AuthenticationProperties::new(), [])
    }

    /// `Results.SignOut(properties, authenticationSchemes)`
    fn sign_out_with<S: Into<String>>(
        properties: AuthenticationProperties,
        schemes: impl IntoIterator<Item = S>,
    ) -> HttpResult {
        let schemes: Vec<String> = schemes.into_iter().map(Into::into).collect();
        HttpResult::new(move |context| async move {
            let schemes = if schemes.is_empty() { vec![None] } else { schemes.into_iter().map(Some).collect() };
            for scheme in schemes {
                context.sign_out_async_with(scheme.as_deref(), &properties).await?;
            }
            Ok(())
        })
    }
}

impl AuthenticationResultsExtensions for Results {}
