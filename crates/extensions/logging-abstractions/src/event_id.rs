//! `EventId`.

use std::fmt;

/// `EventId`: identifies a logging event by number and, optionally, name.
///
/// The name is a `&'static str`, so `EventId` is `Copy` and costs nothing to
/// pass; event ids are declared as constants in practice:
///
/// ```
/// use rustnet_extensions_logging_abstractions::EventId;
/// const ORDER_PLACED: EventId = EventId::new(1001, "OrderPlaced");
/// assert_eq!(ORDER_PLACED.to_string(), "OrderPlaced");
/// assert_eq!(EventId::from(42).to_string(), "42");
/// ```
#[derive(Debug, Clone, Copy, Default, Eq)]
pub struct EventId {
    id: i32,
    name: Option<&'static str>,
}

impl EventId {
    /// `new EventId(id, name)`
    pub const fn new(id: i32, name: &'static str) -> Self {
        Self { id, name: Some(name) }
    }

    /// `new EventId(id)`
    pub const fn from_id(id: i32) -> Self {
        Self { id, name: None }
    }

    /// `Id`
    pub const fn id(&self) -> i32 {
        self.id
    }

    /// `Name`
    pub const fn name(&self) -> Option<&'static str> {
        self.name
    }
}

/// Like .NET, two event ids are equal when their numbers are equal; the
/// name is descriptive only.
impl PartialEq for EventId {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl std::hash::Hash for EventId {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

/// `ToString()`: the name if there is one, otherwise the number.
impl fmt::Display for EventId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name {
            Some(name) => f.pad(name),
            None => fmt::Display::fmt(&self.id, f),
        }
    }
}

/// The implicit `int` conversion.
impl From<i32> for EventId {
    fn from(id: i32) -> Self {
        Self::from_id(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equality_is_by_id() {
        assert_eq!(EventId::new(1, "a"), EventId::new(1, "b"));
        assert_ne!(EventId::from(1), EventId::from(2));
        assert_eq!(EventId::default().id(), 0);
        assert_eq!(EventId::default().name(), None);
    }
}
