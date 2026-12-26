//! Registration, `CookiePolicyMiddleware` and `ITrackingConsentFeature`

use crate::{AppendCookieContext, CookiePolicyOptions, DeleteCookieContext, HttpOnlyPolicy};
use parking_lot::Mutex;
use rustnet_aspnetcore_http::{
    CookieOptions, CookieSecurePolicy, HttpContext, IApplicationBuilder, IResponseCookiesPolicy, RequestDelegate,
    ResponseCookiesPolicyFeature,
};
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, ServiceCollection, ServiceProviderExt};
use rustnet_extensions_logging_abstractions::{ILogger, ILoggerFactory, NullLogger, log_debug, log_trace};
use rustnet_extensions_options::{IOptions, OptionsServiceCollectionExtensions};
use rustnet_system::{Exception, Result};
use std::fmt;
use std::sync::Arc;

/// `CookiePolicyServiceCollectionExtensions`
pub trait CookiePolicyServiceCollectionExtensions {
    /// `AddCookiePolicy(options => ...)`: the options of
    /// [`use_cookie_policy`](CookiePolicyAppBuilderExtensions::use_cookie_policy).
    fn add_cookie_policy(&mut self, configure: impl Fn(&mut CookiePolicyOptions) + Send + Sync + 'static) -> &mut Self;
}

impl CookiePolicyServiceCollectionExtensions for ServiceCollection {
    fn add_cookie_policy(&mut self, configure: impl Fn(&mut CookiePolicyOptions) + Send + Sync + 'static) -> &mut Self {
        self.configure::<CookiePolicyOptions>(configure)
    }
}

/// `CookiePolicyAppBuilderExtensions`
pub trait CookiePolicyAppBuilderExtensions: IApplicationBuilder {
    /// `UseCookiePolicy()`: applies the policy to the cookies that the
    /// middleware and endpoints after it set, so call it before the others,
    /// such as `use_authentication`. Uses the options of `add_cookie_policy`.
    fn use_cookie_policy(&self) -> &Self {
        add(self, |services| match services.get_service::<dyn IOptions<CookiePolicyOptions>>()? {
            Some(options) => options.value(),
            None => Ok(Arc::default()),
        })
    }

    /// `UseCookiePolicy(options)`: with options of its own.
    fn use_cookie_policy_with(&self, options: CookiePolicyOptions) -> &Self {
        let options = Arc::new(options);
        add(self, move |_| Ok(options.clone()))
    }
}

impl<T: IApplicationBuilder + ?Sized> CookiePolicyAppBuilderExtensions for T {}

fn add<T: IApplicationBuilder + ?Sized>(
    app: &T,
    options: impl Fn(&dyn IServiceProvider) -> Result<Arc<CookiePolicyOptions>> + Send + Sync + 'static,
) -> &T {
    app.application_builder().add(Box::new(move |next, services| {
        let options = options(services)?;
        // The setter of .NET's options refuses them.
        for (name, value) in [
            ("consent_cookie.name", options.consent_cookie.name.as_deref().unwrap_or_default()),
            ("consent_cookie_value", &options.consent_cookie_value),
        ] {
            if value.is_empty() {
                return Err(Exception::invalid_operation(format!("CookiePolicyOptions::{name} must not be empty.")));
            }
        }
        let logger = match services.get_service::<dyn ILoggerFactory>()? {
            Some(loggers) => loggers.create_logger("Microsoft.AspNetCore.CookiePolicy.CookiePolicyMiddleware"),
            None => NullLogger::instance(),
        };
        Ok(RequestDelegate::from_boxed(move |context| {
            let features = context.features();
            let policy = Arc::new(Policy {
                options: options.clone(),
                logger: logger.clone(),
                outer: features.get::<ResponseCookiesPolicyFeature>().map(|outer| outer.0.clone()),
                is_consent_needed: Mutex::new(None),
                has_consent: Mutex::new(None),
            });
            features.set(TrackingConsent(policy.clone()));
            features.set(ResponseCookiesPolicyFeature(policy));
            next.invoke(context)
        }))
    }));
    app
}

/// `ResponseCookiesWrapper`: the policy for one request.
struct Policy {
    options: Arc<CookiePolicyOptions>,
    logger: Arc<dyn ILogger>,
    /// That of an earlier middleware, which also applies.
    outer: Option<Arc<dyn IResponseCookiesPolicy>>,
    is_consent_needed: Mutex<Option<bool>>,
    has_consent: Mutex<Option<bool>>,
}

/// The request feature. It can't hold the `HttpContext`, which holds it.
#[derive(Clone)]
struct TrackingConsent(Arc<Policy>);

impl Policy {
    fn is_consent_needed(&self, context: &HttpContext) -> bool {
        if let Some(known) = *self.is_consent_needed.lock() {
            return known;
        }
        // Not under the lock: the application's function may ask as well.
        let needed = self.options.check_consent_needed.as_ref().is_some_and(|check| check(context));
        log_trace!(self.logger, event_id = 1, "Needs consent: {needsConsent}.", needed);
        *self.is_consent_needed.lock().get_or_insert(needed)
    }

    fn has_consent(&self, context: &HttpContext) -> bool {
        *self.has_consent.lock().get_or_insert_with(|| {
            let name = self.options.consent_cookie.name.as_deref().unwrap_or_default();
            let has = context.request().cookies().get(name) == Some(&self.options.consent_cookie_value);
            log_trace!(self.logger, event_id = 2, "Has consent: {hasConsent}.", has);
            has
        })
    }

    fn can_track(&self, context: &HttpContext) -> bool {
        !self.is_consent_needed(context) || self.has_consent(context)
    }

    /// `ApplyPolicy(key, options)`
    fn apply(&self, context: &HttpContext, key: &str, options: &mut CookieOptions) {
        let secure = match self.options.secure {
            CookieSecurePolicy::Always => true,
            CookieSecurePolicy::SameAsRequest => context.request().is_https(),
            CookieSecurePolicy::None => false,
        };
        if secure && !options.secure {
            options.secure = true;
            log_debug!(self.logger, event_id = 7, "Cookie '{key}' upgraded to 'secure'.", key);
        }
        let minimum = self.options.minimum_same_site_policy;
        if options.same_site < minimum {
            options.same_site = minimum;
            log_debug!(
                self.logger,
                event_id = 8,
                "Cookie '{key}' same site mode upgraded to '{mode}'.",
                key,
                format!("{minimum:?}")
            );
        }
        if self.options.http_only == HttpOnlyPolicy::Always && !options.http_only {
            options.http_only = true;
            log_debug!(self.logger, event_id = 9, "Cookie '{key}' upgraded to 'httponly'.", key);
        }
    }

    /// `ApplyAppendPolicy(key, value, options)`: whether to set the cookie.
    fn apply_append(
        &self,
        context: &HttpContext,
        key: &mut String,
        value: &mut String,
        options: &mut CookieOptions,
    ) -> bool {
        let issue_cookie = self.can_track(context) || options.is_essential;
        self.apply(context, key, options);
        let Some(callback) = &self.options.on_append_cookie else { return issue_cookie };
        let mut event = AppendCookieContext {
            context,
            is_consent_needed: self.is_consent_needed(context),
            has_consent: self.has_consent(context),
            cookie_options: options,
            cookie_name: key,
            cookie_value: value,
            issue_cookie,
        };
        callback(&mut event);
        event.issue_cookie
    }

    /// The name, value and options of the consent cookie.
    fn consent_cookie(&self, context: &HttpContext) -> Result<(String, String, CookieOptions)> {
        let cookie = &self.options.consent_cookie;
        let name = cookie.name.clone().unwrap_or_default();
        Ok((name, self.options.consent_cookie_value.clone(), cookie.build(context)?))
    }
}

impl IResponseCookiesPolicy for Policy {
    fn append(
        &self,
        context: &HttpContext,
        key: &mut String,
        value: &mut String,
        options: &mut CookieOptions,
    ) -> Result<bool> {
        if !self.apply_append(context, key, value, options) {
            log_debug!(self.logger, event_id = 5, "Cookie '{key}' suppressed due to consent policy.", key.as_str());
            return Ok(false);
        }
        self.outer.as_ref().map_or(Ok(true), |outer| outer.append(context, key, value, options))
    }

    fn delete(&self, context: &HttpContext, key: &mut String, options: &mut CookieOptions) -> Result<bool> {
        self.apply(context, key, options);
        if let Some(callback) = &self.options.on_delete_cookie {
            let mut event = DeleteCookieContext {
                context,
                is_consent_needed: self.is_consent_needed(context),
                has_consent: self.has_consent(context),
                cookie_options: options,
                cookie_name: key,
                issue_cookie: true,
            };
            callback(&mut event);
            if !event.issue_cookie {
                log_debug!(
                    self.logger,
                    event_id = 6,
                    "Delete cookie '{key}' suppressed due to developer policy.",
                    key.as_str()
                );
                return Ok(false);
            }
        }
        self.outer.as_ref().map_or(Ok(true), |outer| outer.delete(context, key, options))
    }
}

/// `context.Features.Get<ITrackingConsentFeature>()`
pub trait TrackingConsentExtensions {
    /// Whether the user agrees to cookies that aren't essential. `None`
    /// without the cookie policy middleware.
    fn tracking_consent(&self) -> Option<TrackingConsentFeature>;
}

impl TrackingConsentExtensions for HttpContext {
    fn tracking_consent(&self) -> Option<TrackingConsentFeature> {
        let feature = self.features().get::<TrackingConsent>()?;
        Some(TrackingConsentFeature { context: self.clone(), policy: feature.0.clone() })
    }
}

/// `ITrackingConsentFeature`: whether the user agrees to cookies that aren't
/// essential. From
/// [`tracking_consent`](TrackingConsentExtensions::tracking_consent).
#[derive(Clone)]
pub struct TrackingConsentFeature {
    context: HttpContext,
    policy: Arc<Policy>,
}

impl TrackingConsentFeature {
    /// `IsConsentNeeded`: whether this user must be asked.
    pub fn is_consent_needed(&self) -> bool {
        self.policy.is_consent_needed(&self.context)
    }

    /// `HasConsent`: whether the user agreed.
    pub fn has_consent(&self) -> bool {
        self.policy.has_consent(&self.context)
    }

    /// `CanTrack`: whether cookies that aren't essential are set.
    pub fn can_track(&self) -> bool {
        self.policy.can_track(&self.context)
    }

    /// `GrantConsent()`: the user agrees. Sets the consent cookie, unless the
    /// response has started.
    pub fn grant_consent(&self) -> Result<()> {
        let response = self.context.response();
        if !self.has_consent() && !response.has_started() {
            let (name, value, options) = self.policy.consent_cookie(&self.context)?;
            response.cookies().append_with(&name, &value, &options)?;
            log_debug!(self.policy.logger, event_id = 3, "Consent granted.");
        }
        *self.policy.has_consent.lock() = Some(true);
        Ok(())
    }

    /// `WithdrawConsent()`: the user no longer agrees. Deletes the consent
    /// cookie, unless the response has started. Other cookies stay.
    pub fn withdraw_consent(&self) -> Result<()> {
        let response = self.context.response();
        if self.has_consent() && !response.has_started() {
            let (name, _, options) = self.policy.consent_cookie(&self.context)?;
            response.cookies().delete_with(&name, &options)?;
            log_debug!(self.policy.logger, event_id = 4, "Consent withdrawn.");
        }
        *self.policy.has_consent.lock() = Some(false);
        Ok(())
    }

    /// `CreateConsentCookie()`: the consent cookie as text, for a script of
    /// the page to set with `document.cookie`.
    pub fn create_consent_cookie(&self) -> Result<String> {
        let (mut name, mut value, mut options) = self.policy.consent_cookie(&self.context)?;
        self.policy.apply_append(&self.context, &mut name, &mut value, &mut options);
        options.create_cookie_header(&name, &value)
    }
}

impl fmt::Debug for TrackingConsentFeature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TrackingConsentFeature")
    }
}
