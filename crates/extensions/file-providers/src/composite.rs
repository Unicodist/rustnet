//! `Microsoft.Extensions.FileProviders.Composite`.

use crate::{IDirectoryContents, IFileInfo, IFileProvider, NotFoundFileInfo};
use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

/// `CompositeFileProvider`: looks in several providers, in order. The first
/// one that has a file wins, and a directory lists the files of all.
#[derive(Clone, Default)]
pub struct CompositeFileProvider {
    providers: Vec<Arc<dyn IFileProvider>>,
}

impl CompositeFileProvider {
    /// `new CompositeFileProvider(fileProviders)`
    pub fn new(providers: impl IntoIterator<Item = Arc<dyn IFileProvider>>) -> Self {
        Self { providers: providers.into_iter().collect() }
    }

    /// `FileProviders`
    pub fn file_providers(&self) -> &[Arc<dyn IFileProvider>] {
        &self.providers
    }
}

impl IFileProvider for CompositeFileProvider {
    fn get_file_info(&self, subpath: &str) -> Arc<dyn IFileInfo> {
        self.providers
            .iter()
            .map(|provider| provider.get_file_info(subpath))
            .find(|file| file.exists())
            .unwrap_or_else(|| Arc::new(NotFoundFileInfo::new(subpath)))
    }

    fn get_directory_contents(&self, subpath: &str) -> Arc<dyn IDirectoryContents> {
        let directories = self.providers.iter().map(|provider| provider.get_directory_contents(subpath));
        Arc::new(CompositeDirectoryContents(directories.filter(|directory| directory.exists()).collect()))
    }
}

impl fmt::Debug for CompositeFileProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompositeFileProvider").field("providers", &self.providers.len()).finish()
    }
}

/// The directories that exist.
struct CompositeDirectoryContents(Vec<Arc<dyn IDirectoryContents>>);

impl IDirectoryContents for CompositeDirectoryContents {
    fn exists(&self) -> bool {
        !self.0.is_empty()
    }

    fn files(&self) -> Vec<Arc<dyn IFileInfo>> {
        let mut names = HashSet::new();
        let files = self.0.iter().flat_map(|directory| directory.files());
        files.filter(|file| names.insert(file.name().to_owned())).collect()
    }
}
