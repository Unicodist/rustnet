//! The web root and the application's `IWebHostEnvironment`.

use rustnet_aspnetcore_static_files::{IFileProvider, IWebHostEnvironment, NullFileProvider, PhysicalFileProvider};
use rustnet_extensions_hosting::IHostEnvironment;
use rustnet_system::Result;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The configuration key of the web root (`WebHostDefaults.WebRootKey`).
pub(crate) const WEB_ROOT_KEY: &str = "webroot";

/// The directory with the public files, if there is one.
#[derive(Clone)]
pub(crate) struct WebRoot {
    path: Option<PathBuf>,
    provider: Arc<dyn IFileProvider>,
}

impl WebRoot {
    /// `HostingEnvironmentExtensions.Initialize`: `setting`, relative to
    /// the content root and created if it is missing, or else `wwwroot` if
    /// it exists.
    pub fn resolve(content_root: &Path, setting: Option<String>) -> Result<Self> {
        let path = match setting.filter(|setting| !setting.is_empty()) {
            Some(setting) => {
                let path = content_root.join(setting);
                fs::create_dir_all(&path)?;
                path
            }
            None => {
                let path = content_root.join("wwwroot");
                if !path.is_dir() {
                    return Ok(Self { path: None, provider: Arc::new(NullFileProvider) });
                }
                path
            }
        };
        let path = std::path::absolute(path)?;
        let provider = Arc::new(PhysicalFileProvider::new(&path)?);
        Ok(Self { path: Some(path), provider })
    }
}

/// `HostingEnvironment`: the host's environment and the web root.
pub(crate) struct WebHostEnvironment {
    pub host: Arc<dyn IHostEnvironment>,
    pub web_root: WebRoot,
}

impl IHostEnvironment for WebHostEnvironment {
    fn environment_name(&self) -> &str {
        self.host.environment_name()
    }

    fn application_name(&self) -> &str {
        self.host.application_name()
    }

    fn content_root_path(&self) -> &Path {
        self.host.content_root_path()
    }
}

impl IWebHostEnvironment for WebHostEnvironment {
    fn web_root_path(&self) -> Option<&Path> {
        self.web_root.path.as_deref()
    }

    fn web_root_file_provider(&self) -> Arc<dyn IFileProvider> {
        self.web_root.provider.clone()
    }
}
