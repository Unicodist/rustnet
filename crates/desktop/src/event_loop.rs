//! The thread that owns the windows.

use crate::dispatcher::{Command, Dispatcher, WindowCommand, WindowId};
use crate::protocol::{ORIGIN, Protocol, SCHEME, WebResponse, bridge_script, failure, is_in_origin};
use crate::window::{WindowManager, deliver_script};
use crate::{BrowserWindow, BrowserWindowOptions, DesktopOptions, WebPermission};
use http::StatusCode;
#[cfg(target_os = "linux")]
use rustnet_extensions_hosting::ILogger;
use rustnet_extensions_hosting::logging::{log_error, log_warning};
use rustnet_system::{Exception, Result};
use rustnet_threading::Task;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopWindowTarget};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::{Fullscreen, Window, WindowBuilder};
use tokio::sync::oneshot;
use wry::{
    NewWindowResponse, PageLoadEvent, PermissionKind, PermissionResponse, RequestAsyncResponder, WebContext, WebView,
    WebViewBuilder,
};

/// What the windows need from the application.
pub(crate) struct Desktop {
    pub manager: Arc<WindowManager>,
    pub protocol: Arc<Protocol>,
    pub options: Arc<DesktopOptions>,
    pub user_data_folder: PathBuf,
}

/// Runs `start`, then the windows until the application ends, then `stop`.
pub(crate) fn run(
    desktop: Desktop,
    start: impl FnOnce() -> Result<()>,
    stop: impl FnOnce() -> Result<()>,
) -> Result<()> {
    #[cfg(target_os = "linux")]
    enable_sandbox(&desktop.protocol.logger);
    let mut event_loop = create_event_loop()?;
    let dispatcher = desktop.manager.dispatcher.clone();
    dispatcher.attach(event_loop.create_proxy());
    if let Err(exception) = start() {
        dispatcher.stop();
        return Err(exception);
    }
    let mut stop = Some(stop);
    let mut result = Ok(());
    // Declared after the event loop, so that the windows go first.
    let mut windows = Windows::new(desktop);
    let mut finish = |windows: &mut Windows, result: &mut Result<()>| {
        if let Some(stop) = stop.take() {
            windows.close_all();
            let stopped = stop();
            if result.is_ok() {
                *result = stopped;
            }
        }
    };
    event_loop.run_return(|event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        let quit = match event {
            Event::NewEvents(StartCause::Init) => match windows.run_commands(target, true) {
                Ok(quit) => quit,
                Err(exception) => {
                    result = Err(exception);
                    true
                }
            },
            Event::UserEvent(()) => windows.run_commands(target, false).unwrap_or(true),
            Event::WindowEvent { window_id, event: WindowEvent::CloseRequested | WindowEvent::Destroyed, .. } => {
                windows.close_native(window_id)
            }
            // On macOS, quitting from the menu or the dock ends the process
            // after this event, so everything must stop here.
            Event::LoopDestroyed => {
                finish(&mut windows, &mut result);
                true
            }
            _ => false,
        };
        if quit {
            *control_flow = ControlFlow::Exit;
        }
    });
    finish(&mut windows, &mut result);
    result
}

/// Has the processes that run pages put in a sandbox, as Windows and macOS do
/// on their own. WebKitGTK ends the application if that doesn't work, as in
/// most containers, so this first tries the tools it uses.
#[cfg(target_os = "linux")]
fn enable_sandbox(logger: &Arc<dyn ILogger>) {
    use std::process::{Command, Stdio};

    const FORCE: &str = "WEBKIT_FORCE_SANDBOX";
    if [FORCE, "WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS"].iter().any(|name| std::env::var_os(name).is_some()) {
        return;
    }
    let works = |program: &str, arguments: &[&str]| {
        let mut command = Command::new(program);
        command.args(arguments).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        command.status().is_ok_and(|status| status.success())
    };
    let bubblewrap = ["--unshare-all", "--ro-bind", "/", "/", "--proc", "/proc", "--dev", "/dev", "true"];
    let enabled = works("bwrap", &bubblewrap)
        && works("xdg-dbus-proxy", &["--version"])
        // wry has no setting for it. GTK changes the environment too when it
        // starts, so this is no worse a time for it.
        && gtk::glib::setenv(FORCE, "1", false).is_ok();
    if !enabled {
        log_warning!(
            logger,
            event_id = 25,
            "Pages run without a sandbox, because bubblewrap (bwrap) or xdg-dbus-proxy doesn't work here"
        );
    }
}

fn create_event_loop() -> Result<EventLoop<()>> {
    let unavailable =
        |reason: &str| Exception::invalid_operation(format!("The application can't open windows: {reason}"));
    #[cfg(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    if !gtk::is_initialized() {
        // tao panics if this fails, for example on a server without a display.
        std::panic::catch_unwind(gtk::init)
            .map_err(|_| unavailable("run it on the main thread."))?
            .map_err(|error| unavailable(&error.to_string()))?;
    }
    std::panic::catch_unwind(|| tao::event_loop::EventLoopBuilder::<()>::with_user_event().build())
        .map_err(|_| unavailable("run it on the main thread."))
}

struct OpenWindow {
    // Before the window it is in.
    webview: WebView,
    window: Window,
    loaded: bool,
    /// Scripts that wait for the page.
    scripts: Vec<(String, oneshot::Sender<String>)>,
}

struct Windows {
    open: HashMap<WindowId, OpenWindow>,
    ids: HashMap<tao::window::WindowId, WindowId>,
    // After the web views, which use it.
    context: WebContext,
    desktop: Desktop,
}

impl Windows {
    fn new(desktop: Desktop) -> Self {
        let context = WebContext::new(Some(desktop.user_data_folder.clone()));
        Self { open: HashMap::new(), ids: HashMap::new(), context, desktop }
    }

    /// Runs the queued commands and returns whether the application ends.
    /// While it is `starting`, a window that can't be created is an error.
    fn run_commands(&mut self, target: &EventLoopWindowTarget<()>, starting: bool) -> Result<bool> {
        let mut quit = false;
        let mut commands = self.desktop.manager.dispatcher.take().into_iter().peekable();
        while let Some(command) = commands.next() {
            match command {
                Command::Create(id, options) => {
                    // Closed before it opened.
                    let Some(window) = self.desktop.manager.get(id) else { continue };
                    if let Err(exception) = self.create(target, &window, &options) {
                        self.desktop.manager.remove(id);
                        if starting {
                            return Err(exception);
                        }
                        let logger = &self.desktop.protocol.logger;
                        log_error!(logger, exception = &exception, event_id = 20, "Could not create a window");
                        quit |= self.is_last_closed();
                    }
                }
                Command::Window(id, WindowCommand::Send(message)) => {
                    // One script for everything that is sent in a row.
                    let mut messages = vec![message];
                    while let Some(Command::Window(_, WindowCommand::Send(message))) = commands
                        .next_if(|next| matches!(next, Command::Window(next, WindowCommand::Send(_)) if *next == id))
                    {
                        messages.push(message);
                    }
                    if let Some(open) = self.open.get(&id) {
                        let sent =
                            deliver_script(&messages).and_then(|script| web(open.webview.evaluate_script(&script)));
                        self.log_failure(sent);
                    }
                }
                Command::Window(id, WindowCommand::Close) => quit |= self.close(id),
                Command::Window(id, command) => {
                    if let Some(open) = self.open.get_mut(&id) {
                        let done = open.apply(command);
                        self.log_failure(done);
                    }
                }
                Command::Respond(id, responder, response) => {
                    if self.open.contains_key(&id) {
                        responder.respond(response);
                    }
                }
                Command::Exit => quit = true,
            }
        }
        Ok(quit)
    }

    fn log_failure(&self, result: Result<()>) {
        if let Err(exception) = result {
            log_warning!(
                self.desktop.protocol.logger,
                exception = &exception,
                event_id = 21,
                "The system could not change a window"
            );
        }
    }

    fn create(
        &mut self,
        target: &EventLoopWindowTarget<()>,
        handle: &BrowserWindow,
        options: &BrowserWindowOptions,
    ) -> Result<()> {
        let window = native_window(options).build(target).map_err(system)?;
        let webview = self.web_view(&window, handle, options)?;
        self.ids.insert(window.id(), handle.id());
        self.open.insert(handle.id(), OpenWindow { webview, window, loaded: false, scripts: Vec::new() });
        Ok(())
    }

    fn web_view(&mut self, window: &Window, handle: &BrowserWindow, options: &BrowserWindowOptions) -> Result<WebView> {
        let desktop = &self.desktop;
        let logger = desktop.protocol.logger.clone();
        let id = handle.id();
        // On Linux the windows share the scheme's handler, which gets the
        // window's name; elsewhere each has its own.
        let shares_protocol = self.context.is_custom_protocol_registered(SCHEME);
        let name = id.to_string();
        let mut builder = WebViewBuilder::new_with_web_context(&mut self.context)
            .with_id(&name)
            .with_devtools(desktop.options.dev_tools)
            .with_focused(options.show)
            .with_initialization_script_for_main_only(bridge_script(handle.key()), true);
        if !shares_protocol {
            let (manager, protocol) = (desktop.manager.clone(), desktop.protocol.clone());
            builder = builder.with_asynchronous_custom_protocol(SCHEME.to_owned(), move |name, request, responder| {
                let Some(window) = name.parse().ok().and_then(|id| manager.get(id)) else { return };
                let answer =
                    Answer { window: window.id(), responder: Some(responder), dispatcher: manager.dispatcher.clone() };
                let protocol = protocol.clone();
                drop(Task::run(async move {
                    let mut answer = answer;
                    answer.send(protocol.respond(window, request).await);
                    Ok(())
                }));
            });
        }
        if let Some((red, green, blue)) = options.background_color {
            builder = builder.with_background_color((red, green, blue, 255));
        }

        let (allowed, log) = (desktop.options.allowed_origins.clone(), logger.clone());
        builder = builder.with_navigation_handler(move |url| {
            let allow = may_navigate(&url, &allowed);
            if !allow {
                log_warning!(log, event_id = 22, "Blocked a page from opening '{Url}'", origin_of(&url));
            }
            allow
        });
        let log = logger.clone();
        builder = builder.with_new_window_req_handler(move |url, _| {
            log_warning!(log, event_id = 23, "Blocked a page from opening a window for '{Url}'", origin_of(&url));
            NewWindowResponse::Deny
        });
        let permissions = desktop.options.permissions.clone();
        builder = builder.with_permission_handler(move |kind| permission(kind, &permissions));
        let allow_downloads = desktop.options.allow_downloads;
        builder = builder.with_download_started_handler(move |url, _| {
            if !allow_downloads {
                log_warning!(logger, event_id = 24, "Blocked a download from '{Url}'", origin_of(&url));
            }
            allow_downloads
        });
        let dispatcher = desktop.manager.dispatcher.clone();
        builder = builder.with_on_page_load_handler(move |event, _| {
            let loaded = matches!(event, PageLoadEvent::Finished);
            dispatcher.send(Command::Window(id, WindowCommand::SetLoaded(loaded)));
        });

        #[cfg(windows)]
        {
            use wry::WebViewBuilderExtWindows;
            // HTTPS, so that pages count as secure; and no F5, Ctrl+P and
            // the like in a finished application.
            builder = builder.with_https_scheme(true).with_browser_accelerator_keys(desktop.options.dev_tools);
        }

        builder = builder.with_url(&options.url);
        #[cfg(any(windows, target_os = "macos"))]
        return web(builder.build(window));
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            use tao::platform::unix::WindowExtUnix;
            use wry::WebViewBuilderExtUnix;
            let container =
                window.default_vbox().ok_or_else(|| Exception::invalid_operation("The window has no container."))?;
            web(builder.build_gtk(container))
        }
    }

    fn close_native(&mut self, window: tao::window::WindowId) -> bool {
        self.ids.get(&window).copied().is_some_and(|id| self.close(id))
    }

    /// Closes a window and returns whether the application ends with it.
    fn close(&mut self, id: WindowId) -> bool {
        if let Some(open) = self.open.remove(&id) {
            self.ids.remove(&open.window.id());
        }
        self.desktop.manager.remove(id);
        self.is_last_closed()
    }

    fn is_last_closed(&self) -> bool {
        self.desktop.options.quit_when_all_windows_closed && self.desktop.manager.is_empty()
    }

    fn close_all(&mut self) {
        self.desktop.manager.dispatcher.stop();
        self.open.clear();
        self.ids.clear();
        self.desktop.manager.remove_all();
    }
}

impl OpenWindow {
    fn apply(&mut self, command: WindowCommand) -> Result<()> {
        match command {
            WindowCommand::Execute(script, sender) if self.loaded => self.execute(&script, sender)?,
            WindowCommand::Execute(script, sender) => self.scripts.push((script, sender)),
            WindowCommand::SetLoaded(loaded) => {
                self.loaded = loaded;
                if loaded {
                    for (script, sender) in std::mem::take(&mut self.scripts) {
                        self.execute(&script, sender)?;
                    }
                }
            }
            WindowCommand::LoadUrl(url) => {
                self.loaded = false;
                web(self.webview.load_url(&url))?;
            }
            WindowCommand::Reload => {
                self.loaded = false;
                web(self.webview.reload())?;
            }
            WindowCommand::SetTitle(title) => self.window.set_title(&title),
            WindowCommand::SetSize(width, height) => self.window.set_inner_size(LogicalSize::new(width, height)),
            WindowCommand::SetVisible(visible) => self.window.set_visible(visible),
            WindowCommand::Focus => self.window.set_focus(),
            WindowCommand::SetMinimized(minimized) => self.window.set_minimized(minimized),
            WindowCommand::SetMaximized(maximized) => self.window.set_maximized(maximized),
            WindowCommand::SetFullScreen(full) => {
                self.window.set_fullscreen(full.then_some(Fullscreen::Borderless(None)));
            }
            WindowCommand::SetAlwaysOnTop(on_top) => self.window.set_always_on_top(on_top),
            // `run_commands` handles these.
            WindowCommand::Send(_) | WindowCommand::Close => {}
        }
        Ok(())
    }

    fn execute(&self, script: &str, sender: oneshot::Sender<String>) -> Result<()> {
        // wry's callback can run more than once as far as its type says.
        let sender = parking_lot::Mutex::new(Some(sender));
        web(self.webview.evaluate_script_with_callback(script, move |json| {
            if let Some(sender) = sender.lock().take() {
                let _ = sender.send(json);
            }
        }))
    }
}

/// Answers a request also if the handler panics, so that the page doesn't
/// wait forever.
struct Answer {
    window: WindowId,
    responder: Option<RequestAsyncResponder>,
    dispatcher: Arc<Dispatcher>,
}

impl Answer {
    fn send(&mut self, response: WebResponse) {
        if let Some(responder) = self.responder.take() {
            self.dispatcher.send(Command::Respond(self.window, responder, response));
        }
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        if self.responder.is_some() {
            let exception = Exception::new("The handler ended without an answer.");
            self.send(failure(StatusCode::INTERNAL_SERVER_ERROR, &exception));
        }
    }
}

fn native_window(options: &BrowserWindowOptions) -> WindowBuilder {
    let mut builder = WindowBuilder::new()
        .with_title(&options.title)
        .with_inner_size(LogicalSize::new(options.width, options.height))
        .with_resizable(options.resizable)
        .with_decorations(options.frame)
        .with_visible(options.show)
        .with_focused(options.show)
        .with_maximized(options.maximized)
        .with_always_on_top(options.always_on_top);
    if let Some((width, height)) = options.min_size {
        builder = builder.with_min_inner_size(LogicalSize::new(width, height));
    }
    if let Some((width, height)) = options.max_size {
        builder = builder.with_max_inner_size(LogicalSize::new(width, height));
    }
    if let Some((x, y)) = options.position {
        builder = builder.with_position(LogicalPosition::new(x, y));
    }
    if options.full_screen {
        builder = builder.with_fullscreen(Some(Fullscreen::Borderless(None)));
    }
    if let Some((red, green, blue)) = options.background_color {
        builder = builder.with_background_color((red, green, blue, 255));
    }
    builder
}

fn may_navigate(url: &str, allowed_origins: &[String]) -> bool {
    // wry shows some systems' own spelling of the scheme.
    is_in_origin(url, ORIGIN)
        || is_in_origin(url, "app://localhost")
        || url == "about:blank"
        || allowed_origins.iter().any(|origin| is_in_origin(url, origin))
}

/// A URL without its path and query, which may hold secrets that don't
/// belong in a log.
fn origin_of(url: &str) -> &str {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let host = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            &url[..scheme.len() + 3 + host]
        }
        None => url.split_once(':').map_or("", |(scheme, _)| scheme),
    }
}

fn permission(kind: PermissionKind, allowed: &[WebPermission]) -> PermissionResponse {
    let permission = match kind {
        PermissionKind::Microphone => WebPermission::Microphone,
        PermissionKind::Camera => WebPermission::Camera,
        PermissionKind::Geolocation => WebPermission::Geolocation,
        PermissionKind::Notifications => WebPermission::Notifications,
        PermissionKind::ClipboardRead => WebPermission::ClipboardRead,
        PermissionKind::DisplayCapture => WebPermission::DisplayCapture,
        PermissionKind::PointerLock => WebPermission::PointerLock,
        PermissionKind::Autoplay => return PermissionResponse::Default,
        _ => return PermissionResponse::Deny,
    };
    if allowed.contains(&permission) { PermissionResponse::Allow } else { PermissionResponse::Deny }
}

fn web<T>(result: wry::Result<T>) -> Result<T> {
    result.map_err(system)
}

fn system(error: impl std::fmt::Display) -> Exception {
    Exception::invalid_operation(format!("The window system reported an error: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_navigate_only_to_allowed_origins() {
        let allowed = ["https://example.com".to_owned()];
        for url in [&format!("{ORIGIN}/x"), "about:blank", "https://example.com/login?a", "https://example.com"] {
            assert!(may_navigate(url, &allowed), "{url}");
        }
        for url in [
            "https://example.com.evil.com/",
            "http://example.com/",
            "app://localhost.evil/",
            "app://other/",
            "https://app.localhost.evil.com/",
            "file:///etc/passwd",
            "data:text/html,x",
            "about:srcdoc",
            "blob:x",
        ] {
            assert!(!may_navigate(url, &allowed), "{url}");
        }
    }

    #[test]
    fn logs_have_no_paths() {
        assert_eq!(origin_of("https://a.com/reset?token=1"), "https://a.com");
        assert_eq!(origin_of("https://a.com?token=1"), "https://a.com");
        assert_eq!(origin_of("data:text/html,secret"), "data");
    }

    #[test]
    fn permissions_are_denied_unless_listed() {
        assert_eq!(permission(PermissionKind::Camera, &[]), PermissionResponse::Deny);
        assert_eq!(permission(PermissionKind::Camera, &[WebPermission::Microphone]), PermissionResponse::Deny);
        assert_eq!(permission(PermissionKind::Camera, &[WebPermission::Camera]), PermissionResponse::Allow);
        assert_eq!(permission(PermissionKind::FileSystemAccess, &[WebPermission::Camera]), PermissionResponse::Deny);
    }
}
