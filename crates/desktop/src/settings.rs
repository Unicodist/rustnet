//! `DesktopOptions` and `BrowserWindowOptions`.

use rustnet_system::{Exception, Result};
use rustnet_text_json::JsonSerializerOptions;
use std::path::PathBuf;

/// What pages may do, and where the application keeps its browser data.
/// Everything a page doesn't need is off by default.
///
/// ```
/// use rustnet_desktop::*;
///
/// let mut builder = DesktopApplication::create_builder();
/// builder.services.configure::<DesktopOptions>(|options| {
///     options.permissions.push(WebPermission::Microphone);
///     options.allowed_origins.push("https://accounts.example.com".to_owned());
/// });
/// ```
#[derive(Debug, Clone)]
pub struct DesktopOptions {
    /// The `Content-Security-Policy` of the application's pages. The default,
    /// [`DEFAULT_CONTENT_SECURITY_POLICY`](Self::DEFAULT_CONTENT_SECURITY_POLICY),
    /// loads nothing from the network and runs no inline scripts, so text
    /// that ends up in a page as HTML can't run code. Calls to Rust need
    /// `connect-src 'self'`. `None` sends no policy.
    pub content_security_policy: Option<String>,
    /// Origins that windows may navigate to besides the application itself,
    /// such as `https://accounts.example.com`: lower case, without a path.
    /// Their pages can't call Rust and don't receive events.
    ///
    /// On Linux and macOS this also holds for the pages in frames, so a frame
    /// that the content security policy allows needs its origin here too.
    pub allowed_origins: Vec<String>,
    /// What pages may use without asking. Everything else is denied, as far
    /// as the web view asks: WebView2 and macOS don't ask about
    /// [`PointerLock`](WebPermission::PointerLock), and macOS decides on its
    /// own about everything but the microphone, the camera and the screen.
    pub permissions: Vec<WebPermission>,
    /// Whether pages may download files to the user's downloads folder. For
    /// a file that the page made itself, use a `blob:` URL.
    pub allow_downloads: bool,
    /// Whether the browser's developer tools, reload shortcuts and the like
    /// are available. On by default in debug builds, and never available in
    /// release builds.
    pub dev_tools: bool,
    /// Where cookies, local storage and caches are kept. By default a folder
    /// named after the application in the user's local application data. macOS
    /// chooses the place itself, and keeps the data of each folder name apart;
    /// before macOS 14, all of them share the application's data.
    pub user_data_folder: Option<PathBuf>,
    /// How values are written for pages and read from them:
    /// [`JsonSerializerOptions::web`] by default, with `camelCase` names.
    pub json_serializer_options: JsonSerializerOptions,
    /// Whether the application stops once its last window is closed. On by
    /// default.
    pub quit_when_all_windows_closed: bool,
}

impl DesktopOptions {
    /// The default [`content_security_policy`](Self::content_security_policy).
    pub const DEFAULT_CONTENT_SECURITY_POLICY: &'static str = "default-src 'self'; style-src 'self' 'unsafe-inline'; \
        img-src 'self' data: blob:; media-src 'self' data: blob:; font-src 'self' data:; object-src 'none'; \
        frame-src 'none'; frame-ancestors 'none'; form-action 'none'; base-uri 'none'";

    pub(crate) fn validate(&self) -> Result<()> {
        if let Some(policy) = &self.content_security_policy {
            if http::HeaderValue::from_str(policy).is_err() {
                return Err(Exception::argument(
                    "content_security_policy",
                    "The content security policy must be a single line of visible characters.",
                ));
            }
        }
        match self.allowed_origins.iter().find(|origin| !is_origin(origin)) {
            Some(origin) => Err(Exception::argument(
                "allowed_origins",
                format!(
                    "'{origin}' is not an origin. Write it as in 'https://example.com' or 'http://localhost:5173': in \
                     lower case, without a path and without the default port."
                ),
            )),
            None => Ok(()),
        }
    }
}

impl Default for DesktopOptions {
    fn default() -> Self {
        Self {
            content_security_policy: Some(Self::DEFAULT_CONTENT_SECURITY_POLICY.to_owned()),
            allowed_origins: Vec::new(),
            permissions: Vec::new(),
            allow_downloads: false,
            dev_tools: cfg!(debug_assertions),
            user_data_folder: None,
            json_serializer_options: JsonSerializerOptions::web(),
            quit_when_all_windows_closed: true,
        }
    }
}

/// Whether `origin` is written the way browsers write origins, so that it can
/// be compared with the start of a URL.
fn is_origin(origin: &str) -> bool {
    let (host, default_port) = match (origin.strip_prefix("https://"), origin.strip_prefix("http://")) {
        (Some(host), _) => (host, ":443"),
        (_, Some(host)) => (host, ":80"),
        _ => return false,
    };
    let (name, port) = match host.rsplit_once(':') {
        Some((name, port)) if !port.ends_with(']') => (name, Some(port)),
        _ => (host, None),
    };
    let ipv6 = name.strip_prefix('[').and_then(|name| name.strip_suffix(']'));
    let valid_name = match ipv6 {
        Some(address) => address.parse::<std::net::Ipv6Addr>().is_ok_and(|parsed| parsed.to_string() == address),
        None => {
            !name.is_empty()
                && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b'_'))
        }
    };
    let valid_port = port.is_none_or(|port| port.parse::<u16>().is_ok_and(|number| number.to_string() == port));
    valid_name && valid_port && !host.ends_with(default_port)
}

/// Something a page can only use if [`DesktopOptions::permissions`] has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WebPermission {
    /// Record sound.
    Microphone,
    /// Record video.
    Camera,
    /// Know where the user is.
    Geolocation,
    /// Show notifications.
    Notifications,
    /// Read what the user copied, without a paste.
    ClipboardRead,
    /// Record the screen or a window.
    DisplayCapture,
    /// Hide and hold the mouse pointer.
    PointerLock,
}

/// How a window looks and what it shows, for
/// [`IWindowManager::create_window`](crate::IWindowManager::create_window).
/// Sizes and positions are in logical pixels.
///
/// ```
/// use rustnet_desktop::BrowserWindowOptions;
///
/// let options = BrowserWindowOptions { title: "Settings".into(), url: "/settings.html".into(), ..Default::default() };
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct BrowserWindowOptions {
    /// The text in the title bar.
    pub title: String,
    /// The page: a path in the application's content such as `/index.html`,
    /// or a URL whose origin is in [`DesktopOptions::allowed_origins`].
    pub url: String,
    /// The width of the page.
    pub width: f64,
    /// The height of the page.
    pub height: f64,
    /// The smallest size the user can give the window.
    pub min_size: Option<(f64, f64)>,
    /// The largest size the user can give the window.
    pub max_size: Option<(f64, f64)>,
    /// Where the window opens; the system decides by default.
    pub position: Option<(f64, f64)>,
    /// Whether the user can change the size.
    pub resizable: bool,
    /// Whether the window has a title bar and borders.
    pub frame: bool,
    /// Whether the window is visible at first.
    pub show: bool,
    /// Whether the window is maximized at first.
    pub maximized: bool,
    /// Whether the window fills the screen at first.
    pub full_screen: bool,
    /// Whether the window stays above others.
    pub always_on_top: bool,
    /// The color (red, green, blue) until the page has drawn itself. Set it
    /// to the page's own background to avoid a flash.
    pub background_color: Option<(u8, u8, u8)>,
}

impl Default for BrowserWindowOptions {
    fn default() -> Self {
        Self {
            title: String::new(),
            url: "/".to_owned(),
            width: 800.0,
            height: 600.0,
            min_size: None,
            max_size: None,
            position: None,
            resizable: true,
            frame: true,
            show: true,
            maximized: false,
            full_screen: false,
            always_on_top: false,
            background_color: None,
        }
    }
}

impl BrowserWindowOptions {
    pub(crate) fn validate(&self) -> Result<()> {
        let sizes = [
            ("width/height", Some((self.width, self.height))),
            ("min_size", self.min_size),
            ("max_size", self.max_size),
        ];
        for (name, size) in sizes {
            if let Some((width, height)) = size {
                check_size(name, width, height)?;
            }
        }
        match self.position {
            Some((x, y)) if !(x.is_finite() && y.is_finite()) => {
                Err(Exception::argument_out_of_range("position", "The position must be finite."))
            }
            _ => Ok(()),
        }
    }
}

pub(crate) fn check_size(name: &str, width: f64, height: f64) -> Result<()> {
    // Window systems use 16-bit sizes; larger ones crash some of them.
    if [width, height].iter().all(|side| (1.0..=32767.0).contains(side)) {
        Ok(())
    } else {
        Err(Exception::argument_out_of_range(name, "A window's sides must be between 1 and 32767 pixels long."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_are_written_as_browsers_write_them() {
        for origin in ["https://example.com", "http://localhost:5173", "http://127.0.0.1:80", "https://[::1]:8443"] {
            assert_eq!(is_origin(origin), origin != "http://127.0.0.1:80", "{origin}");
        }
        for origin in [
            "",
            "*",
            "null",
            "example.com",
            "https://",
            "https://Example.com",
            "https://example.com/",
            "https://a.com/b",
            "https://user@a.com",
            "https://a.com:443",
            "https://a.com:0443",
            "https://a.com:",
            "https://a.com:99999",
            "file:///",
            "javascript://a",
            "https://*.a.com",
            "https://a.com?x",
            "https://[::1",
            "https://[0:0::1]",
        ] {
            assert!(!is_origin(origin), "{origin}");
        }
    }

    #[test]
    fn bad_options_are_refused() {
        assert!(DesktopOptions::default().validate().is_ok());
        let policy = Some("default-src 'self'\r\nX-Evil: 1".to_owned());
        assert!(DesktopOptions { content_security_policy: policy, ..Default::default() }.validate().is_err());
        assert!(BrowserWindowOptions::default().validate().is_ok());
        for width in [f64::NAN, f64::INFINITY, 0.0, -5.0, 1e9] {
            assert!(BrowserWindowOptions { width, ..Default::default() }.validate().is_err());
        }
        assert!(BrowserWindowOptions { position: Some((f64::NAN, 0.0)), ..Default::default() }.validate().is_err());
    }
}
