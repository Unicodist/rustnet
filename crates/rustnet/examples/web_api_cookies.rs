//! A game that keeps its state in a cookie which players can't read or change:
//! `cargo run --example web_api_cookies --features aspnetcore-data-protection`,
//! then open <http://localhost:5000> and reload it.

use rustnet::prelude::*;
use std::sync::Arc;

const COOKIE: &str = "score";

fn main() -> Result<()> {
    let mut builder = WebApplication::create_builder_with_args(std::env::args().skip(1));
    builder.services.add_data_protection().set_application_name("web_api_cookies");
    let app = builder.build()?;

    app.map_get("/", |context: HttpContext, provider: Arc<dyn IDataProtectionProvider>| async move {
        let protector = provider.create_protector("Game.Score");
        // A cookie that is missing, or that someone else made, starts at zero.
        let cookies = context.request().cookies();
        let score = cookies.get(COOKIE).and_then(|cookie| protector.unprotect_string(cookie).ok()?.parse::<u32>().ok());
        let score = score.unwrap_or(0) + 1;

        let options = CookieOptions {
            http_only: true,
            same_site: SameSiteMode::Lax,
            max_age: Some(TimeSpan::from_days(30.0)?),
            ..Default::default()
        };
        let cookie = protector.protect_string(&score.to_string())?;
        context.response().cookies().append_with(COOKIE, &cookie, &options)?;
        Result::Ok(format!("Your score is {score}."))
    });

    app.map_get("/reset", |context: HttpContext| async move {
        context.response().cookies().delete(COOKIE)?;
        context.response().redirect("/")
    });

    app.run()
}
