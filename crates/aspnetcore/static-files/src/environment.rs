//! `IWebHostEnvironment`.

use rustnet_extensions_file_providers::IFileProvider;
use rustnet_extensions_hosting_abstractions::IHostEnvironment;
use std::path::Path;
use std::sync::Arc;

/// `IWebHostEnvironment`: the hosting environment of a web application.
/// `WebApplicationBuilder` registers one as `dyn IWebHostEnvironment`.
pub trait IWebHostEnvironment: IHostEnvironment {
    /// `WebRootPath`: the absolute path of the directory with the
    /// application's public files, by default `wwwroot` in the content root.
    /// `None` if there is none.
    fn web_root_path(&self) -> Option<&Path>;

    /// `WebRootFileProvider`: the files in the web root.
    fn web_root_file_provider(&self) -> Arc<dyn IFileProvider>;
}
