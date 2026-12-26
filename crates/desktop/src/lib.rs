//! # rustnet-desktop
//!
//! Desktop applications whose user interface is a web page, as in Electron,
//! with the logic in Rust. A window shows the page in the web view that comes
//! with the system: WebView2 on Windows, WebKit on macOS and WebKitGTK on
//! Linux. No browser is shipped with the application.
//!
//! ```no_run
//! use rustnet_desktop::*;
//!
//! fn main() -> rustnet_system::Result<()> {
//!     let mut builder = DesktopApplication::create_builder_with_args(std::env::args().skip(1));
//!     // builder.services.add_singleton::<dyn INoteStore, NoteStore>();
//!     // builder.use_content(embedded_content!("wwwroot": "index.html", "app.js"));
//!     let app = builder.build()?;
//!
//!     app.handle("greet", |_event, name: String| async move { Ok(format!("Hello, {name}!")) })?;
//!
//!     app.create_window(BrowserWindowOptions { title: "My app".into(), ..Default::default() })?;
//!     app.run()
//! }
//! ```
//!
//! ```js
//! // wwwroot/app.js
//! const greeting = await rustnet.invoke("greet", "Ada");
//! rustnet.on("progress", (percent) => { bar.value = percent; });
//! ```
//!
//! | Electron | rustnet |
//! |---|---|
//! | `ipcMain.handle(channel, handler)` | [`DesktopApplication::handle`], [`handle_bytes`](DesktopApplication::handle_bytes) |
//! | `ipcRenderer.invoke(channel, ...)` | `rustnet.invoke(channel, ...)`, `rustnet.invokeBytes(channel, bytes)` |
//! | `webContents.send(channel, value)` | [`BrowserWindow::send`], [`WindowManagerExtensions::broadcast`] |
//! | `ipcRenderer.on`, `once`, `off` | `rustnet.on`, `once`, `off` |
//! | `new BrowserWindow(options)` | [`DesktopApplication::create_window`], [`IWindowManager::create_window`] |
//! | `webContents.executeJavaScript(code)` | [`BrowserWindow::execute_javascript`] |
//! | `app.quit()` | `app.lifetime().stop_application()` |
//!
//! The application is built on the generic host, like a `WebApplication`:
//! services, configuration, logging and hosted services work the same, and
//! everything from `rustnet-extensions-hosting` is re-exported. Handlers get
//! services from their [event](IpcInvokeEvent::services), and any service can
//! take an `Arc<dyn IWindowManager>`.
//!
//! ## Security
//!
//! Text from outside that a page shows as HTML by mistake must not reach the
//! user's computer. So, unless [`DesktopOptions`] says otherwise:
//!
//! - Pages come from the application itself, inside the process. No port is
//!   opened.
//! - Pages can call the registered handlers and nothing else. Each window has
//!   a key for its calls, which frames and other sites don't get.
//! - A strict `Content-Security-Policy` stops inline scripts and everything
//!   from the network.
//! - Windows can't navigate to other sites or open new windows, pages can't
//!   download files, and the camera, the microphone and the like are off.
//! - The processes that run pages are in a sandbox. On Linux that needs
//!   `bwrap` and `xdg-dbus-proxy`, which come with WebKitGTK on most systems;
//!   without them, a warning is logged.
//! - Release builds have no developer tools, and read settings and pages next
//!   to the executable, not from the folder they are started in.
//!   [`embedded_content!`] puts the pages inside it.
//!
//! ## Linux
//!
//! Building needs WebKitGTK's development files: `libwebkit2gtk-4.1-dev` on
//! Debian and Ubuntu, `webkit2gtk4.1-devel` on Fedora, `webkit2gtk-4.1` on
//! Arch. Users need `libwebkit2gtk-4.1-0`. On Windows, WebView2 is part of
//! Windows 11 and of updated Windows 10.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod application;
mod content;
mod dispatcher;
mod event_loop;
mod ipc;
mod protocol;
mod settings;
mod window;

pub use application::{DesktopApplication, DesktopApplicationBuilder, DesktopApplicationOptions};
pub use content::{
    ContentFuture, ContentRange, ContentRangeFuture, DirectoryContent, EmbeddedContent, IContentProvider,
    PartialContent,
};
pub use ipc::IpcInvokeEvent;
pub use rustnet_extensions_hosting::*;
pub use settings::{BrowserWindowOptions, DesktopOptions, WebPermission};
pub use window::{BrowserWindow, IWindowManager, WindowManagerExtensions};
