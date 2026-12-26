//! `CookieAuthenticationHandler`

use crate::{
    CookieAuthenticationOptions, CookieSignedInContext, CookieSigningInContext, CookieSigningOutContext,
    CookieSlidingExpirationContext, CookieValidatePrincipalContext, RedirectContext,
};
use parking_lot::Mutex;
use rustnet_aspnetcore_authentication::events::raise;
use rustnet_aspnetcore_authentication::{
    AuthenticateResult, AuthenticationHandler, AuthenticationHandlerContext, AuthenticationProperties,
    AuthenticationSchemeOptions, AuthenticationTicket,
};
use rustnet_aspnetcore_http::{CookieOptions, HttpContext, PathString, QueryString, Results, StatusCodes};
use rustnet_extensions_dependency_injection_abstractions::Injectable;
use rustnet_security_claims::{Claim, ClaimTypes, ClaimsIdentity, ClaimsPrincipal};
use rustnet_system::Result;
use std::sync::Arc;
use tokio::sync::OnceCell;

type Options = CookieAuthenticationOptions;
type Context = AuthenticationHandlerContext<Options>;

/// The claim with the key of an [`ITicketStore`](crate::ITicketStore).
const SESSION_ID_CLAIM: &str = "Microsoft.AspNetCore.Authentication.Cookies-SessionId";

/// `CookieAuthenticationHandler`: the scheme's handler. Added by
/// [`add_cookie`](crate::CookieExtensions::add_cookie).
#[derive(Debug, Injectable)]
pub struct CookieAuthenticationHandler {
    #[inject(default)]
    state: Arc<State>,
}

/// What the scheme knows about the request.
#[derive(Debug, Default)]
struct State {
    /// What the request's cookie says.
    cookie: OnceCell<AuthenticateResult>,
    /// The key in the ticket store, and whose it is.
    session: Mutex<Option<(String, ClaimsPrincipal)>>,
    renewal: Mutex<Renewal>,
}

/// A new cookie for a user who stays signed in.
#[derive(Debug, Default)]
struct Renewal {
    ticket: Option<AuthenticationTicket>,
    /// `state.renew` runs when the response starts.
    registered: bool,
    /// The request signed in or out itself.
    superseded: bool,
}

impl State {
    /// `EnsureCookieTicket()`
    async fn cookie(&self, context: &Context) -> Result<&AuthenticateResult> {
        self.cookie.get_or_try_init(|| self.read_cookie(context)).await
    }

    /// `ReadCookieTicket()`
    async fn read_cookie(&self, context: &Context) -> Result<AuthenticateResult> {
        let (options, http) = (context.options(), context.http_context());
        let cookie = options.manager()?.get_request_cookie(http, options.cookie_name()?)?;
        let Some(cookie) = cookie.filter(|cookie| !cookie.is_empty()) else {
            return Ok(AuthenticateResult::no_result());
        };
        let Some(mut ticket) = options.data_format()?.unprotect(&cookie) else {
            return Ok(AuthenticateResult::fail_with_message("Unprotect ticket failed"));
        };
        let session = ticket.principal().claims().find(|claim| claim.claim_type() == SESSION_ID_CLAIM);
        let session = session.map(|claim| claim.value().to_owned());
        match (&options.session_store, session) {
            (Some(store), Some(key)) => {
                let Some(stored) = store.retrieve_async(http, &key).await? else {
                    return Ok(AuthenticateResult::fail_with_message("Identity missing in session store"));
                };
                if is_expired(&stored, options) {
                    store.remove_async(http, &key).await?;
                } else {
                    *self.session.lock() = Some((key, stored.principal().clone()));
                }
                ticket = stored;
            }
            (Some(_), None) => return Ok(AuthenticateResult::fail_with_message("SessionId missing")),
            // Of a time when there was a store. It doesn't say who it is.
            (None, Some(_)) => return Ok(AuthenticateResult::fail_with_message("No session store")),
            (None, None) => {}
        }
        if is_expired(&ticket, options) {
            return Ok(AuthenticateResult::fail_with_message("Ticket expired"));
        }
        Ok(AuthenticateResult::success(ticket))
    }

    /// `RequestRefresh(ticket, replacedPrincipal)`: sends `ticket` in a new
    /// cookie that is valid as long as the old one was from the start.
    fn request_renewal(self: &Arc<Self>, context: &Context, ticket: AuthenticationTicket) -> Result<()> {
        let mut properties = ticket.properties().clone();
        let (Some(issued), Some(expires)) = (properties.issued_utc, properties.expires_utc) else { return Ok(()) };
        let now = context.options().utc_now();
        properties.issued_utc = Some(now);
        // Past the last date there is, for a sign-in that never expires.
        properties.expires_utc = Some(now.add(expires.subtract_offset(issued)).unwrap_or(expires));
        let scheme = ticket.authentication_scheme();
        let ticket = AuthenticationTicket::with_properties(ticket.principal().clone(), properties, scheme);

        let response = context.http_context().response();
        let mut renewal = self.renewal.lock();
        if response.has_started() {
            return Ok(()); // Too late. The next request does it.
        }
        renewal.ticket = Some(ticket);
        if !std::mem::replace(&mut renewal.registered, true) {
            let (state, http) = (self.clone(), context.http_context().clone());
            let (options, scheme) = (context.options().clone(), context.scheme().name().to_owned());
            response.on_starting(move || async move { state.renew(&http, &options, &scheme).await })?;
        }
        Ok(())
    }

    /// `FinishResponseAsync()`
    async fn renew(&self, http: &HttpContext, options: &Options, scheme: &str) -> Result<()> {
        let ticket = {
            let mut renewal = self.renewal.lock();
            renewal.ticket.take().filter(|_| !renewal.superseded)
        };
        let Some(mut ticket) = ticket else { return Ok(()) };
        let mut cookie_options = cookie_options(options, http, &original_path_base(http))?;
        if ticket.properties().is_persistent {
            cookie_options.expires = ticket.properties().expires_utc;
        }
        let session = self.session.lock().as_ref().map(|(key, _)| key.clone());
        if let (Some(store), Some(key)) = (&options.session_store, session) {
            if store.retrieve_async(http, &key).await?.is_none() {
                return Ok(()); // Another request signed the user out meanwhile.
            }
            store.renew_async(http, &key, ticket).await?;
            ticket = session_ticket(key, options, scheme);
        }
        let value = options.data_format()?.protect(&ticket)?;
        options.manager()?.append_response_cookie(http, options.cookie_name()?, &value, &cookie_options)?;
        prevent_caching(http)
    }

    /// The request signs in or out, so what its cookie said is over.
    fn supersede(&self) {
        let mut renewal = self.renewal.lock();
        renewal.superseded = true;
        renewal.ticket = None;
    }

    /// Keeps `ticket` in the store. Returns the one for the cookie.
    async fn store(&self, context: &Context, ticket: AuthenticationTicket) -> Result<AuthenticationTicket> {
        let (options, http) = (context.options(), context.http_context());
        let Some(store) = &options.session_store else { return Ok(ticket) };
        let principal = ticket.principal().clone();
        let session = self.session.lock().clone();
        let key = match session {
            Some((key, user)) if is_same_user(&user, &principal) => {
                store.renew_async(http, &key, ticket).await?;
                key
            }
            // Somebody may have planted a key they know in this browser. It
            // must not become this user's.
            other => {
                let key = store.store_async(http, ticket).await?;
                if let Some((old, _)) = other {
                    store.remove_async(http, &old).await?;
                }
                key
            }
        };
        *self.session.lock() = Some((key.clone(), principal));
        Ok(session_ticket(key, options, context.scheme().name()))
    }
}

fn is_expired(ticket: &AuthenticationTicket, options: &Options) -> bool {
    ticket.properties().expires_utc.is_some_and(|expires| expires < options.utc_now())
}

/// Whether both have the same identifier. A name doesn't count: two users can
/// share one.
fn is_same_user(first: &ClaimsPrincipal, second: &ClaimsPrincipal) -> bool {
    let identifier = first.find_first(ClaimTypes::NAME_IDENTIFIER);
    identifier.is_some() && identifier == second.find_first(ClaimTypes::NAME_IDENTIFIER)
}

/// The ticket for the cookie when the real one is in the store.
fn session_ticket(key: String, options: &Options, scheme: &str) -> AuthenticationTicket {
    let mut claim = Claim::new(SESSION_ID_CLAIM, key);
    if let Some(issuer) = &options.claims_issuer {
        claim = claim.with_issuer(issuer.clone());
    }
    AuthenticationTicket::new(ClaimsIdentity::new([claim], scheme.to_owned()).into(), scheme)
}

fn original_path_base(http: &HttpContext) -> PathString {
    let feature = http.features().get::<rustnet_aspnetcore_authentication::AuthenticationFeature>();
    feature.map_or_else(|| http.request().path_base(), |feature| feature.original_path_base.clone())
}

/// `BuildCookieOptions()`, with the application's base path as the path unless
/// there is another (`RequestPathBaseCookieBuilder`).
fn cookie_options(options: &Options, http: &HttpContext, path_base: &PathString) -> Result<CookieOptions> {
    let mut cookie = options.cookie.build(http)?;
    if options.cookie.path.is_none() {
        let path = path_base.to_uri_component().replace(';', "%3B");
        cookie.path = Some(if path.is_empty() { "/".to_owned() } else { path });
    }
    cookie.expires = None;
    Ok(cookie)
}

/// A cache that kept the response would give one user's cookie to others.
fn prevent_caching(http: &HttpContext) -> Result<()> {
    let headers = http.response().headers();
    headers.set("Cache-Control", "no-cache,no-store")?;
    headers.set("Pragma", "no-cache")?;
    headers.set("Expires", "Thu, 01 Jan 1970 00:00:00 GMT")
}

/// `ApplyHeaders(...)`: goes on to the page the application or, at `path`, the
/// query names.
async fn finish(context: &Context, path: &PathString, properties: AuthenticationProperties) -> Result<()> {
    let http = context.http_context();
    prevent_caching(http)?;
    if http.response().status_code() != StatusCodes::STATUS_200_OK {
        return Ok(());
    }
    let mut target = properties.redirect_uri.clone().filter(|uri| !uri.is_empty());
    let rest = context.original_path().starts_with_segments(path.value());
    if target.is_none() && rest.is_some_and(|rest| !rest.has_value()) {
        let query = http.request().query();
        let url = query.get(&context.options().return_url_parameter);
        // Anybody can make a link with a query.
        target = url.filter(|url| url.starts_with('/') && Results::is_local_url(url)).map(str::to_owned);
    }
    match target {
        Some(target) => context.options().events.return_url(RedirectContext::new(context, properties, target)).await,
        None => Ok(()),
    }
}

/// The URL of one of the application's pages, which can send the user back.
fn page_with_return_url(context: &Context, page: &PathString, properties: &AuthenticationProperties) -> String {
    let return_url = properties.redirect_uri.clone().filter(|uri| !uri.is_empty()).unwrap_or_else(|| {
        let (base, path) = (context.original_path_base(), context.original_path());
        let query = context.http_context().request().query_string();
        format!("{}{}{query}", base.to_uri_component(), path.to_uri_component())
    });
    let query = QueryString::create([(context.options().return_url_parameter.as_str(), return_url.as_str())]);
    context.build_redirect_uri(&format!("{}{query}", page.to_uri_component()))
}

impl AuthenticationHandler for CookieAuthenticationHandler {
    type Options = CookieAuthenticationOptions;

    const AUTHENTICATES_BEFORE_CHALLENGE: bool = false;

    fn scheme_options(options: &Options) -> Option<&AuthenticationSchemeOptions> {
        Some(options)
    }

    async fn handle_authenticate_async(&self, context: &Context) -> Result<AuthenticateResult> {
        let options = context.options();
        let result = self.state.cookie(context).await?;
        let Some(ticket) = result.ticket() else { return Ok(result.clone()) };

        // `CheckForRefreshAsync`
        let properties = ticket.properties();
        let slides = options.sliding_expiration && properties.allow_refresh.unwrap_or(true);
        if let (true, Some(issued), Some(expires)) = (slides, properties.issued_utc, properties.expires_utc) {
            let now = options.utc_now();
            let (elapsed, remaining) = (now.subtract_offset(issued), expires.subtract_offset(now));
            let event = CookieSlidingExpirationContext::new(context, ticket.clone(), elapsed, remaining);
            raise(&options.events.check_sliding_expiration, event.clone()).await?;
            if event.should_renew() {
                self.state.request_renewal(context, ticket.clone())?;
            }
        }

        let scheme = context.scheme().name();
        if options.events.validate_principal.is_none() {
            let ticket =
                AuthenticationTicket::with_properties(ticket.principal().clone(), ticket.properties().clone(), scheme);
            return Ok(AuthenticateResult::success(ticket));
        }
        let event = CookieValidatePrincipalContext::new(context, ticket);
        raise(&options.events.validate_principal, event.clone()).await?;
        let Some(principal) = event.principal() else {
            // They must not get a new cookie either.
            self.state.renewal.lock().ticket = None;
            return Ok(AuthenticateResult::fail_with_message("No principal."));
        };
        let ticket = AuthenticationTicket::with_properties(principal, event.properties(), scheme);
        if event.should_renew() {
            self.state.request_renewal(context, ticket.clone())?;
        }
        Ok(AuthenticateResult::success(ticket))
    }

    async fn handle_challenge_async(&self, context: &Context, properties: &AuthenticationProperties) -> Result<()> {
        let options = context.options();
        let url = page_with_return_url(context, &options.login_path, properties);
        options.events.login(RedirectContext::new(context, properties.clone(), url)).await
    }

    async fn handle_forbidden_async(&self, context: &Context, properties: &AuthenticationProperties) -> Result<()> {
        let options = context.options();
        let url = page_with_return_url(context, &options.access_denied_path, properties);
        options.events.access_denied(RedirectContext::new(context, properties.clone(), url)).await
    }

    async fn handle_sign_in_async(
        &self,
        context: &Context,
        user: ClaimsPrincipal,
        mut properties: AuthenticationProperties,
    ) -> Result<()> {
        let (options, http) = (context.options(), context.http_context());
        self.state.supersede();
        // Finds the session of the user who was signed in before.
        self.state.cookie(context).await?;

        let issued = *properties.issued_utc.get_or_insert_with(|| options.utc_now());
        if properties.expires_utc.is_none() {
            properties.expires_utc = Some(issued.add(options.expire_time_span)?);
        }
        let cookie = cookie_options(options, http, &context.original_path_base())?;
        let event = CookieSigningInContext::new(context, user, properties, cookie);
        raise(&options.events.signing_in, event.clone()).await?;
        let (user, properties, mut cookie) = (event.principal(), event.properties(), event.cookie_options());
        if properties.is_persistent {
            cookie.expires = Some(match properties.expires_utc {
                Some(expires) => expires,
                None => issued.add(options.expire_time_span)?,
            });
        }

        let ticket = AuthenticationTicket::with_properties(user.clone(), properties.clone(), context.scheme().name());
        let ticket = self.state.store(context, ticket).await?;
        let value = options.data_format()?.protect(&ticket)?;
        options.manager()?.append_response_cookie(http, options.cookie_name()?, &value, &cookie)?;

        let event = CookieSignedInContext::new(context, user, properties);
        raise(&options.events.signed_in, event.clone()).await?;
        finish(context, &options.login_path, event.properties()).await
    }

    async fn handle_sign_out_async(&self, context: &Context, properties: &AuthenticationProperties) -> Result<()> {
        let (options, http) = (context.options(), context.http_context());
        self.state.supersede();
        self.state.cookie(context).await?;
        let session = self.state.session.lock().take();
        if let (Some(store), Some((key, _))) = (&options.session_store, session) {
            store.remove_async(http, &key).await?;
        }
        let cookie = cookie_options(options, http, &context.original_path_base())?;
        let event = CookieSigningOutContext::new(context, properties.clone(), cookie);
        raise(&options.events.signing_out, event.clone()).await?;
        options.manager()?.delete_cookie(http, options.cookie_name()?, &event.cookie_options())?;
        finish(context, &options.logout_path, event.properties()).await
    }
}
