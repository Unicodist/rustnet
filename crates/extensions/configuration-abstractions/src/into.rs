//! Conversions to `Arc<dyn IConfiguration>`.

use crate::{IConfiguration, IConfigurationRoot, IConfigurationSection};
use std::sync::Arc;

/// Converts a shared configuration object (a root, a section, the
/// manager, or any `Arc<T: IConfiguration>`) into `Arc<dyn IConfiguration>`.
///
/// APIs that take "a configuration" (`bind`, `configure_from`, ...) accept
/// `impl IntoConfiguration`, so callers can pass `config.get_section("X")`
/// or `&config` directly, the way .NET passes an `IConfigurationSection`
/// where an `IConfiguration` is expected.
pub trait IntoConfiguration {
    /// Performs the conversion.
    fn into_configuration(self) -> Arc<dyn IConfiguration>;
}

impl IntoConfiguration for Arc<dyn IConfiguration> {
    #[inline]
    fn into_configuration(self) -> Arc<dyn IConfiguration> {
        self
    }
}

impl IntoConfiguration for &Arc<dyn IConfiguration> {
    #[inline]
    fn into_configuration(self) -> Arc<dyn IConfiguration> {
        self.clone()
    }
}

impl<T: IConfiguration + 'static> IntoConfiguration for Arc<T> {
    #[inline]
    fn into_configuration(self) -> Arc<dyn IConfiguration> {
        self
    }
}

impl<T: IConfiguration + 'static> IntoConfiguration for &Arc<T> {
    #[inline]
    fn into_configuration(self) -> Arc<dyn IConfiguration> {
        self.clone()
    }
}

impl IntoConfiguration for Arc<dyn IConfigurationSection> {
    #[inline]
    fn into_configuration(self) -> Arc<dyn IConfiguration> {
        self.upcast_configuration_arc()
    }
}

impl IntoConfiguration for &Arc<dyn IConfigurationSection> {
    #[inline]
    fn into_configuration(self) -> Arc<dyn IConfiguration> {
        self.clone().upcast_configuration_arc()
    }
}

impl IntoConfiguration for Arc<dyn IConfigurationRoot> {
    #[inline]
    fn into_configuration(self) -> Arc<dyn IConfiguration> {
        self.upcast_configuration_arc()
    }
}

impl IntoConfiguration for &Arc<dyn IConfigurationRoot> {
    #[inline]
    fn into_configuration(self) -> Arc<dyn IConfiguration> {
        self.clone().upcast_configuration_arc()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_extensions_primitives::IChangeToken;
    use rustnet_system::Result;

    struct Leaf;

    impl IConfiguration for Leaf {
        fn get(&self, key: &str) -> Option<String> {
            (key == "k").then(|| "v".to_owned())
        }
        fn set(&self, _: &str, _: Option<&str>) -> Result<()> {
            Ok(())
        }
        fn get_section(&self, _: &str) -> Arc<dyn IConfigurationSection> {
            Arc::new(Leaf)
        }
        fn get_children(&self) -> Vec<Arc<dyn IConfigurationSection>> {
            Vec::new()
        }
        fn get_reload_token(&self) -> Arc<dyn IChangeToken> {
            Arc::new(crate::ConfigurationReloadToken::new())
        }
        fn as_section(&self) -> Option<&dyn IConfigurationSection> {
            Some(self)
        }
    }

    impl IConfigurationSection for Leaf {
        fn key(&self) -> &str {
            "leaf"
        }
        fn path(&self) -> &str {
            "a:leaf"
        }
        fn value(&self) -> Option<String> {
            Some("x".to_owned())
        }
        fn set_value(&self, _: Option<&str>) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn section_keeps_its_section_identity() {
        let section: Arc<dyn IConfigurationSection> = Arc::new(Leaf);
        let config = (&section).into_configuration();
        assert_eq!(config.get("k").as_deref(), Some("v"));
        assert_eq!(config.as_section().map(|s| s.path().to_owned()).as_deref(), Some("a:leaf"));
        let concrete = Arc::new(Leaf).into_configuration();
        assert!(concrete.as_section().is_some());
    }
}
