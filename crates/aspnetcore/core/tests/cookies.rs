//! Cookies and Data Protection in an application, with a client that keeps
//! cookies as a browser does.

use rustnet_aspnetcore::*;
use rustnet_aspnetcore_data_protection::*;
use rustnet_net_http::{HttpClient, SocketsHttpHandler};
use rustnet_system::Result;
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::Arc;

type Provider = Arc<dyn IDataProtectionProvider>;

async fn start(keys: &Path) -> (WebApplication, String) {
    let mut builder = WebApplication::create_builder();
    builder.logging().clear_providers();
    builder.web_host().configure_kestrel(|options| {
        options.listen(Ipv4Addr::LOCALHOST, 0);
    });
    builder.services.add_data_protection().persist_keys_to_file_system(keys);
    let app = builder.build().unwrap();
    app.map_get(
        "/set/{name}",
        |context: HttpContext, provider: Provider, FromRoute(name): FromRoute<String>| async move {
            let protected = provider.create_protector("name").protect_string(&name)?;
            let options = CookieOptions { http_only: true, ..Default::default() };
            context.response().cookies().append_with("name", &protected, &options)?;
            context.response().cookies().append("plain", "a b;é")?;
            Result::Ok(Results::no_content())
        },
    );
    app.map_get("/get", |context: HttpContext, provider: Provider| async move {
        let cookies = context.request().cookies();
        let name = cookies.get("name").map(|cookie| provider.create_protector("name").unprotect_string(cookie));
        let name = name.transpose()?.unwrap_or_else(|| "nobody".into());
        Result::Ok(format!("{name}, {}", cookies.get("plain").unwrap_or("nothing")))
    });
    app.map_get("/forget", |context: HttpContext| async move {
        context.response().cookies().delete("name")?;
        Result::Ok(Results::no_content())
    });
    app.start_async().await.unwrap();
    assert_eq!(std::fs::read_dir(keys).unwrap().count(), 1, "the key is made at the start");
    let url = app.urls().to_vec().remove(0);
    (app, url)
}

#[tokio::test]
async fn a_client_brings_cookies_back() {
    let keys = tempfile::tempdir().unwrap();
    let (app, url) = start(keys.path()).await;
    let mut handler = SocketsHttpHandler::new();
    handler.set_use_proxy(false);
    let client = HttpClient::with_handler(handler);
    let get = async |url: &str, path: &str| client.get_string_async(format!("{url}{path}")).await.unwrap();
    assert_eq!(get(&url, "/get").await, "nobody, nothing");
    get(&url, "/set/Ada").await;
    assert_eq!(get(&url, "/get").await, "Ada, a b;é");

    // The next process has the same keys. Cookies don't depend on the port.
    app.stop_async().await.unwrap();
    let (_app, url) = start(keys.path()).await;
    assert_eq!(get(&url, "/get").await, "Ada, a b;é");
    get(&url, "/forget").await;
    assert_eq!(get(&url, "/get").await, "nobody, a b;é");
}
