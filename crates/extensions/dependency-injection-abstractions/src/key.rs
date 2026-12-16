//! Service identities and keys.

use std::any::TypeId;
use std::borrow::Cow;
use std::fmt;

/// The key of a keyed service (`[FromKeyedServices("key")]`,
/// `AddKeyedSingleton<T>(key)`).
///
/// .NET keys are arbitrary objects; rustnet keys are strings or integers,
/// which covers how keys are used in practice while staying `Eq + Hash`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ServiceKey {
    /// A string key, e.g. `"primary"`.
    String(Cow<'static, str>),
    /// An integer key.
    Int(i128),
}

impl fmt::Display for ServiceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::String(s) => f.write_str(s),
            Self::Int(i) => write!(f, "{i}"),
        }
    }
}

impl From<&'static str> for ServiceKey {
    fn from(s: &'static str) -> Self {
        Self::String(Cow::Borrowed(s))
    }
}

impl From<String> for ServiceKey {
    fn from(s: String) -> Self {
        Self::String(Cow::Owned(s))
    }
}

macro_rules! int_keys {
    ($($t:ty),*) => {$(
        impl From<$t> for ServiceKey {
            fn from(i: $t) -> Self {
                Self::Int(i as i128)
            }
        }
    )*};
}
int_keys!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, usize);

/// Identifies a service type: the `Type` of `typeof(TService)`.
#[derive(Debug, Clone, Copy)]
pub struct ServiceType {
    id: TypeId,
    name: &'static str,
}

impl ServiceType {
    /// The service type for `T` (which may be a `dyn Trait`).
    pub fn of<T: ?Sized + 'static>() -> Self {
        Self { id: TypeId::of::<T>(), name: std::any::type_name::<T>() }
    }
    /// The `TypeId` of the service type.
    pub fn id(&self) -> TypeId {
        self.id
    }
    /// The type's name, for diagnostics.
    pub fn name(&self) -> &'static str {
        self.name
    }
}

impl PartialEq for ServiceType {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl Eq for ServiceType {}
impl std::hash::Hash for ServiceType {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

impl fmt::Display for ServiceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)
    }
}

/// A service type plus an optional key: what a resolution asks for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ServiceIdentifier {
    /// The requested service type.
    pub service_type: ServiceType,
    /// The service key, for keyed services.
    pub key: Option<ServiceKey>,
}

impl ServiceIdentifier {
    /// An unkeyed identifier for `T`.
    pub fn of<T: ?Sized + 'static>() -> Self {
        Self { service_type: ServiceType::of::<T>(), key: None }
    }
    /// A keyed identifier for `T`.
    pub fn keyed<T: ?Sized + 'static>(key: impl Into<ServiceKey>) -> Self {
        Self { service_type: ServiceType::of::<T>(), key: Some(key.into()) }
    }
}

impl fmt::Display for ServiceIdentifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.key {
            Some(k) => write!(f, "{} (key '{k}')", self.service_type),
            None => write!(f, "{}", self.service_type),
        }
    }
}
