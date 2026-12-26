//! `EF`

/// `EF`: what isn't about one context.
#[derive(Debug)]
pub struct EF;

impl EF {
    /// `EF.IsDesignTime`: whether a command of `rustnet ef` runs the
    /// application, to get at its contexts. The command ends it when the service
    /// provider has been built, so most applications don't need to know. One that
    /// does something before, such as asking the user or waiting for another
    /// server, can leave that out.
    pub fn is_design_time() -> bool {
        #[cfg(feature = "design")]
        return crate::design::is_design_time();
        #[cfg(not(feature = "design"))]
        false
    }
}
