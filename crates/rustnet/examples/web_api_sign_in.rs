//! A website whose users sign in, and stay signed in with an encrypted cookie:
//! `cargo run --example web_api_sign_in --features aspnetcore`, then open
//! <http://localhost:5000>. The users are `ada`, an administrator, and `bob`,
//! both with the password `password`.

use rustnet::microsoft::asp_net_core::http::{HttpResult, QueryCollection};
use rustnet::prelude::*;

/// The role of the user with this password. A real application has a hash of
/// each password in its database.
fn find_role(name: &str, password: &str) -> Option<&'static str> {
    match name {
        "ada" if password == "password" => Some("admin"),
        "bob" if password == "password" => Some("reader"),
        _ => None,
    }
}

fn page(body: &str) -> HttpResult {
    Results::content(format!("<!doctype html><title>Members</title>{body}"), "text/html; charset=utf-8")
}

fn login_page(message: &str) -> HttpResult {
    // The form goes to this page's own address, so it keeps the return URL.
    page(&format!(
        "<p>{message}</p>
         <form method='post'>
           <input name='name' placeholder='Name'> <input name='password' type='password' placeholder='Password'>
           <button>Sign in</button>
         </form>"
    ))
}

fn main() -> Result<()> {
    let mut builder = WebApplication::create_builder_with_args(std::env::args().skip(1));
    builder.authentication().add_cookie_with(|options| {
        options.login_path = "/login".into();
        options.logout_path = "/logout".into();
        options.access_denied_path = "/denied".into();
        options.expire_time_span = TimeSpan::from_ticks(TimeSpan::TICKS_PER_HOUR);
    });
    builder.services.add_authorization_with(|options| {
        options.add_policy("Admins", |policy| policy.require_role(["admin"]));
    });
    let app = builder.build()?;

    app.map_get("/", |user: ClaimsPrincipal| async move {
        let sign_out = "<form method='post' action='/logout?ReturnUrl=/'><button>Sign out</button></form>";
        page(&match user.name() {
            Some(name) => format!("<p>Hello {name}. <a href='/admin'>Administration</a></p>{sign_out}"),
            None => "<p>Hello. <a href='/members'>For members</a></p>".to_owned(),
        })
    });
    app.map_get("/members", || page("<p>Members only.</p><a href='/'>Home</a>")).require_authorization();
    app.map_get("/admin", || page("<p>Administrators only.</p>")).require_authorization_policy("Admins");
    app.map_get("/denied", || page("<p>You may not see that page.</p><a href='/'>Home</a>"));

    app.map_get("/login", || login_page("Please sign in."));
    app.map_post("/login", |context: HttpContext| async move {
        let form = context.request().read_body_as_string_async().await?;
        let form = QueryCollection::parse(&form);
        let (name, password) = (form.get("name").unwrap_or_default(), form.get("password").unwrap_or_default());
        let Some(role) = find_role(name, password) else {
            return Result::Ok(login_page("The name or the password is wrong."));
        };
        let claims = [Claim::new(ClaimTypes::NAME, name), Claim::new(ClaimTypes::ROLE, role)];
        let user = ClaimsIdentity::new(claims, CookieAuthenticationDefaults::AUTHENTICATION_SCHEME);
        // Remembered when the browser closes. Then goes on to the return URL.
        let properties = AuthenticationProperties { is_persistent: true, ..Default::default() };
        Ok(Results::sign_in_with(user, properties, None))
    });
    app.map_post("/logout", Results::sign_out);

    app.run()
}
