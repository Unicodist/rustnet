//! `BrowserWindow` and `IWindowManager`.

use crate::BrowserWindowOptions;
use crate::dispatcher::{Command, Dispatcher, Script, WindowCommand, WindowId};
use crate::protocol::{ORIGIN, is_in_origin};
use crate::settings::check_size;
use parking_lot::RwLock;
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use rustnet_system::{Exception, Guid, Result};
use rustnet_text_json::{JavaScriptEncoder, JsonSerializer, JsonSerializerOptions};
use rustnet_threading::{CancellationToken, CancellationTokenSource, Task};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::fmt;
use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::task::Poll;
use std::time::Duration;
use tokio::sync::oneshot;

/// A window that shows a page. This is a handle: clones stand for the same
/// window, dropping them doesn't close it, and it can be used from any thread.
///
/// Changes happen on the thread that owns the windows, shortly after the
/// method returns and in the order they were made. After the window has
/// closed they do nothing.
#[derive(Clone)]
pub struct BrowserWindow(Arc<Inner>);

struct Inner {
    id: WindowId,
    key: String,
    dispatcher: Arc<Dispatcher>,
    json: Arc<JsonSerializerOptions>,
    allowed_origins: Arc<[String]>,
    closed: CancellationTokenSource,
}

impl BrowserWindow {
    /// The window's number, unique while the application runs.
    pub fn id(&self) -> u64 {
        self.0.id
    }

    /// What the page's calls must carry; see [`crate::protocol`].
    pub(crate) fn key(&self) -> &str {
        &self.0.key
    }

    /// Canceled once the window has closed.
    pub fn closed(&self) -> CancellationToken {
        self.0.closed.token()
    }

    pub(crate) fn notify_closed(&self) {
        self.0.closed.cancel();
    }

    fn command(&self, command: WindowCommand) {
        if !self.0.closed.is_cancellation_requested() {
            self.0.dispatcher.send(Command::Window(self.0.id, command));
        }
    }

    /// Sends `value` to the page's listeners for `channel`, those added with
    /// `rustnet.on(channel, listener)`. As in Electron, a page that has no
    /// listener yet misses it. Only the application's own pages receive it.
    /// Fails if `value` has no JSON form.
    pub fn send<T: Serialize + ?Sized>(&self, channel: &str, value: &T) -> Result<()> {
        self.send_message(event_message(channel, value, &self.0.json)?);
        Ok(())
    }

    pub(crate) fn send_message(&self, message: String) {
        self.command(WindowCommand::Send(message));
    }

    /// Runs JavaScript in the page and returns the value of its last
    /// expression. A script that throws has the value `null`, and a promise
    /// has no value either.
    ///
    /// Scripts wait until the page has loaded. If that takes more than 30
    /// seconds, this fails with `TimeoutException`, and the script never
    /// runs. Later scripts then no longer wait for that load, if the window
    /// has shown a page before.
    ///
    /// Never build `script` from text that comes from elsewhere: it runs with
    /// everything the page can do. Pass data with [`send`](Self::send).
    pub async fn execute_javascript<T: DeserializeOwned>(&self, script: impl Into<String>) -> Result<T> {
        let (result, mut receiver) = oneshot::channel();
        let claimed = Arc::new(AtomicBool::new(false));
        self.command(WindowCommand::Execute(Script { code: script.into(), result, claimed: claimed.clone() }));
        let mut timeout = pin!(Task::delay(Duration::from_secs(30)));
        let mut timed_out = false;
        let json = poll_fn(|context| {
            if let Poll::Ready(json) = Pin::new(&mut receiver).poll(context) {
                return Poll::Ready(Ok(json));
            }
            if !timed_out && timeout.as_mut().poll(context).is_ready() {
                timed_out = true;
                // Afterwards the script decides how long it takes.
                if !claimed.swap(true, Ordering::SeqCst) {
                    self.command(WindowCommand::StopWaiting);
                    return Poll::Ready(Err(Exception::timeout()));
                }
            }
            Poll::Pending
        });
        let json = json.await?.map_err(|_| Exception::object_disposed("BrowserWindow"))?;
        // Some web views have no JSON for `undefined`.
        let json = if json.is_empty() || json == "undefined" { "null" } else { &json };
        JsonSerializer::deserialize_with_options(json, &self.0.json)
    }

    /// Shows another page: a path in the application's content, or a URL
    /// whose origin is in
    /// [`DesktopOptions::allowed_origins`](crate::DesktopOptions::allowed_origins).
    pub fn load_url(&self, url: &str) -> Result<()> {
        self.command(WindowCommand::LoadUrl(resolve_url(url, &self.0.allowed_origins)?));
        Ok(())
    }

    /// Loads the page again.
    pub fn reload(&self) {
        self.command(WindowCommand::Reload);
    }

    /// Changes the text in the title bar.
    pub fn set_title(&self, title: impl Into<String>) {
        self.command(WindowCommand::SetTitle(title.into()));
    }

    /// Changes the size of the page, in logical pixels.
    pub fn set_size(&self, width: f64, height: f64) -> Result<()> {
        check_size("width/height", width, height)?;
        self.command(WindowCommand::SetSize(width, height));
        Ok(())
    }

    /// Shows the window and gives it the focus.
    pub fn show(&self) {
        self.command(WindowCommand::SetVisible(true));
        self.command(WindowCommand::Focus);
    }

    /// Hides the window. It keeps running.
    pub fn hide(&self) {
        self.command(WindowCommand::SetVisible(false));
    }

    /// Brings the window to the front.
    pub fn focus(&self) {
        self.command(WindowCommand::Focus);
    }

    /// Minimizes the window.
    pub fn minimize(&self) {
        self.command(WindowCommand::SetMinimized(true));
    }

    /// Maximizes the window.
    pub fn maximize(&self) {
        self.command(WindowCommand::SetMaximized(true));
    }

    /// Returns a minimized or maximized window to its size.
    pub fn restore(&self) {
        self.command(WindowCommand::SetMinimized(false));
        self.command(WindowCommand::SetMaximized(false));
    }

    /// Fills the screen, or stops doing so.
    pub fn set_full_screen(&self, full_screen: bool) {
        self.command(WindowCommand::SetFullScreen(full_screen));
    }

    /// Keeps the window above others, or stops doing so.
    pub fn set_always_on_top(&self, always_on_top: bool) {
        self.command(WindowCommand::SetAlwaysOnTop(always_on_top));
    }

    /// Closes the window.
    pub fn close(&self) {
        self.command(WindowCommand::Close);
    }
}

impl PartialEq for BrowserWindow {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for BrowserWindow {}

impl fmt::Debug for BrowserWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Without the key.
        f.debug_struct("BrowserWindow")
            .field("id", &self.0.id)
            .field("closed", &self.0.closed.is_cancellation_requested())
            .finish()
    }
}

fn event_message<T: Serialize + ?Sized>(channel: &str, value: &T, json: &JsonSerializerOptions) -> Result<String> {
    // Many lines would only make it longer.
    let compact;
    let json = if json.write_indented {
        compact = JsonSerializerOptions { write_indented: false, ..json.clone() };
        &compact
    } else {
        json
    };
    Ok(format!("[{},{}]", JsonSerializer::serialize(channel)?, JsonSerializer::serialize_with_options(value, json)?))
}

/// The script that delivers `messages`. It checks the page again, because the
/// window may show another site by now.
pub(crate) fn deliver_script(messages: &[String]) -> Result<String> {
    // Parsing JSON text is faster than evaluating it as JavaScript, and safe
    // for keys like `__proto__`.
    let options =
        JsonSerializerOptions { encoder: JavaScriptEncoder::UNSAFE_RELAXED_JSON_ESCAPING, ..Default::default() };
    let json = JsonSerializer::serialize_with_options(&format!("[{}]", messages.join(",")), &options)?;
    Ok(format!(
        "if (location.protocol + \"//\" + location.host === \"{ORIGIN}\" && window.__rustnetDeliver) \
         window.__rustnetDeliver({json});"
    ))
}

/// Encodes what a path, a query and a fragment can't have as it is. Web views
/// do the rest, except on macOS (`strict`): there the system refuses URLs that
/// don't follow the original standard to the letter.
fn encode(url: &str, strict: bool) -> String {
    const UNSAFE: &AsciiSet = &CONTROLS.add(b' ').add(b'"').add(b'<').add(b'>');
    const STRICT: &AsciiSet = &UNSAFE.add(b'`').add(b'{').add(b'}').add(b'|').add(b'\\').add(b'^').add(b'[').add(b']');
    const STRICT_FRAGMENT: &AsciiSet = &STRICT.add(b'#');
    if !strict {
        return utf8_percent_encode(url, UNSAFE).to_string();
    }
    match url.split_once('#') {
        Some((path, fragment)) => {
            format!("{}#{}", utf8_percent_encode(path, STRICT), utf8_percent_encode(fragment, STRICT_FRAGMENT))
        }
        None => utf8_percent_encode(url, STRICT).to_string(),
    }
}

fn has_valid_escapes(url: &str) -> bool {
    url.split('%').skip(1).all(|rest| rest.as_bytes().iter().take(2).filter(|b| b.is_ascii_hexdigit()).count() == 2)
}

/// The full URL of a page that a window may show.
fn resolve_url(url: &str, allowed_origins: &[String]) -> Result<String> {
    // `//host` would be another site.
    if url.starts_with('/') && !url.starts_with("//") && !url.contains(['\\', '\n', '\r', '\t']) {
        return if has_valid_escapes(url) {
            Ok(format!("{ORIGIN}{}", encode(url, cfg!(target_os = "macos"))))
        } else {
            Err(Exception::argument(
                "url",
                format!("'{url}' has a '%' that isn't followed by two digits. Write it as '%25'."),
            ))
        };
    }
    // An invalid URL ends the application on some systems.
    let valid = has_valid_escapes(url) && url.bytes().all(|b| b.is_ascii_graphic()) && url.parse::<http::Uri>().is_ok();
    if valid && allowed_origins.iter().any(|origin| is_in_origin(url, origin)) {
        // Not the host: an IPv6 address has brackets.
        let host = url.find("://").map_or(0, |scheme| scheme + 3);
        let path = url[host..].find(['/', '?', '#']).map_or(url.len(), |path| host + path);
        return Ok(format!("{}{}", &url[..path], encode(&url[path..], cfg!(target_os = "macos"))));
    }
    Err(Exception::argument(
        "url",
        format!(
            "'{url}' is not a page that windows may show. Use a path that starts with '/', or add the URL's origin to \
             DesktopOptions::allowed_origins."
        ),
    ))
}

/// Opens windows and finds the open ones. Registered as a singleton, so any
/// service can take an `Arc<dyn IWindowManager>`.
pub trait IWindowManager: Send + Sync {
    /// Opens a window. It appears once the application runs.
    ///
    /// If the system can't create it, the application stops with the error
    /// if it was still starting; later, the error is logged and the window
    /// counts as closed.
    fn create_window(&self, options: BrowserWindowOptions) -> Result<BrowserWindow>;

    /// The open windows, oldest first.
    fn get_all_windows(&self) -> Vec<BrowserWindow>;
}

/// [`BrowserWindow::send`] to every window.
pub trait WindowManagerExtensions: IWindowManager {
    /// Sends `value` to the listeners for `channel` in every window.
    fn broadcast<T: Serialize + ?Sized>(&self, channel: &str, value: &T) -> Result<()> {
        let windows = self.get_all_windows();
        if let Some(first) = windows.first() {
            let message = event_message(channel, value, &first.0.json)?;
            windows.iter().for_each(|window| window.send_message(message.clone()));
        }
        Ok(())
    }
}

impl<M: IWindowManager + ?Sized> WindowManagerExtensions for M {}

/// What the options give every window.
struct WindowDefaults {
    json: Arc<JsonSerializerOptions>,
    allowed_origins: Arc<[String]>,
}

pub(crate) struct WindowManager {
    pub dispatcher: Arc<Dispatcher>,
    defaults: WindowDefaults,
    windows: RwLock<BTreeMap<WindowId, BrowserWindow>>,
    next_id: AtomicU64,
}

impl WindowManager {
    pub fn new(json: JsonSerializerOptions, allowed_origins: &[String]) -> Self {
        Self {
            dispatcher: Arc::default(),
            defaults: WindowDefaults { json: Arc::new(json), allowed_origins: allowed_origins.into() },
            windows: RwLock::default(),
            next_id: AtomicU64::new(1),
        }
    }

    pub fn get(&self, id: WindowId) -> Option<BrowserWindow> {
        self.windows.read().get(&id).cloned()
    }

    pub fn is_empty(&self) -> bool {
        self.windows.read().is_empty()
    }

    pub fn remove_all(&self) {
        let windows = std::mem::take(&mut *self.windows.write());
        windows.values().for_each(BrowserWindow::notify_closed);
    }

    /// Forgets the window and tells those who wait for it to close.
    pub fn remove(&self, id: WindowId) {
        let window = self.windows.write().remove(&id);
        if let Some(window) = window {
            window.notify_closed();
        }
    }
}

impl IWindowManager for WindowManager {
    fn create_window(&self, options: BrowserWindowOptions) -> Result<BrowserWindow> {
        options.validate()?;
        let url = resolve_url(&options.url, &self.defaults.allowed_origins)?;
        if self.dispatcher.is_stopped() {
            return Err(Exception::invalid_operation("The application has stopped."));
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let window = BrowserWindow(Arc::new(Inner {
            id,
            key: Guid::new_guid().to_string(),
            dispatcher: self.dispatcher.clone(),
            json: self.defaults.json.clone(),
            allowed_origins: self.defaults.allowed_origins.clone(),
            closed: CancellationTokenSource::new(),
        }));
        self.windows.write().insert(id, window.clone());
        // The application may have stopped, and forgotten its windows, since
        // the check above.
        if self.dispatcher.is_stopped() {
            self.remove(id);
            return Err(Exception::invalid_operation("The application has stopped."));
        }
        self.dispatcher.send(Command::Create(id, Box::new(BrowserWindowOptions { url, ..options })));
        Ok(window)
    }

    fn get_all_windows(&self) -> Vec<BrowserWindow> {
        self.windows.read().values().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_show_only_allowed_pages() {
        let allowed = ["https://example.com".to_owned()];
        assert_eq!(resolve_url("/a?b#c", &allowed).unwrap(), format!("{ORIGIN}/a?b#c"));
        assert_eq!(resolve_url("https://example.com/x", &allowed).unwrap(), "https://example.com/x");
        assert_eq!(resolve_url("/my café.html#a", &[]).unwrap(), format!("{ORIGIN}/my%20caf%C3%A9.html#a"));
        assert_eq!(encode("/a[1]?b|c#/d{e}#f g", false), "/a[1]?b|c#/d{e}#f%20g");
        assert_eq!(encode("/a[1]?b|c#/d{e}#f g", true), "/a%5B1%5D?b%7Cc#/d%7Be%7D%23f%20g");
        assert_eq!(resolve_url("/a%20b", &[]).unwrap(), format!("{ORIGIN}/a%20b"));
        for url in ["/100%", "/%zz", "/%4", "https://example.com/a b", "https://example.com/é", "https://example.com/%"]
        {
            assert!(resolve_url(url, &allowed).is_err(), "{url}");
        }
        for url in [
            "",
            "a.html",
            "//evil.com",
            "/\\evil.com",
            "/\t/evil.com",
            "https://example.com.evil.com/",
            "https://example.com@evil.com/",
            "https://example.com:8443/",
            "http://example.com/",
            "javascript:alert(1)",
            "data:text/html,x",
            "file:///etc/passwd",
        ] {
            assert!(resolve_url(url, &allowed).is_err(), "{url}");
        }
    }

    #[test]
    fn events_are_delivered_as_data() {
        let message = event_message("a\"b", &"</script>\u{2028}'\\\n", &JsonSerializerOptions::web()).unwrap();
        let script = deliver_script(&[message.clone(), message]).unwrap();
        let argument = script.split_once("window.__rustnetDeliver(").unwrap().1.strip_suffix(");").unwrap();
        let batch: String = serde_json::from_str(argument).unwrap();
        let events: Vec<(String, String)> = serde_json::from_str(&batch).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0], ("a\"b".to_owned(), "</script>\u{2028}'\\\n".to_owned()));
    }

    #[test]
    fn closed_windows_leave_the_manager() {
        let manager = WindowManager::new(JsonSerializerOptions::web(), &[]);
        let window = manager.create_window(BrowserWindowOptions::default()).unwrap();
        assert_ne!(window.key(), manager.create_window(BrowserWindowOptions::default()).unwrap().key());
        assert!(!format!("{window:?}").contains(window.key()));
        assert_eq!(manager.get_all_windows().len(), 2);
        manager.remove(window.id());
        assert!(window.closed().is_cancellation_requested());
        assert_eq!(manager.get_all_windows().len(), 1);
        manager.dispatcher.stop();
        assert!(manager.create_window(BrowserWindowOptions::default()).is_err());
    }
}
