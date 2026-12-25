// No console window next to the finished application on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use rustnet::prelude::*;

fn main() -> Result<()> {
    let mut builder = DesktopApplication::create_builder_with_args(std::env::args().skip(1));

    // Add services to the container with builder.services.

    // The pages are compiled into the executable. List new files here.
    builder.use_content(embedded_content!("wwwroot": "index.html", "app.js", "styles.css"));

    let app = builder.build()?;

    // What pages can call with `rustnet.invoke(...)`.
    app.handle("greet", greet)?;

    app.create_window(BrowserWindowOptions { title: "{{name}}".into(), ..Default::default() })?;

    app.run()
}

async fn greet(_event: IpcInvokeEvent, name: String) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Exception::argument("name", "Please enter a name."));
    }
    Ok(format!("Hello, {name}! This is Rust."))
}
