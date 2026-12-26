//! `JsonTokenType`, `JsonValueKind` and the containers around a token.

/// `JsonTokenType`: what [`Utf8JsonReader::read`](crate::Utf8JsonReader::read)
/// found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum JsonTokenType {
    /// `None`: nothing has been read yet.
    #[default]
    None,
    /// `StartObject`: a `{`.
    StartObject,
    /// `EndObject`: a `}`.
    EndObject,
    /// `StartArray`: a `[`.
    StartArray,
    /// `EndArray`: a `]`.
    EndArray,
    /// `PropertyName`: the name of a property and its colon.
    PropertyName,
    /// `Comment`: a comment, only with
    /// [`JsonCommentHandling::Allow`](crate::JsonCommentHandling::Allow).
    Comment,
    /// `String`: a string that is a value.
    String,
    /// `Number`: a number.
    Number,
    /// `True`: the literal `true`.
    True,
    /// `False`: the literal `false`.
    False,
    /// `Null`: the literal `null`.
    Null,
}

impl JsonTokenType {
    pub(crate) fn is_start(self) -> bool {
        matches!(self, Self::StartObject | Self::StartArray)
    }

    /// The kind of the value that starts with this token.
    pub(crate) fn value_kind(self) -> JsonValueKind {
        match self {
            Self::StartObject => JsonValueKind::Object,
            Self::StartArray => JsonValueKind::Array,
            Self::String => JsonValueKind::String,
            Self::Number => JsonValueKind::Number,
            Self::True => JsonValueKind::True,
            Self::False => JsonValueKind::False,
            Self::Null => JsonValueKind::Null,
            Self::None | Self::EndObject | Self::EndArray | Self::PropertyName | Self::Comment => {
                JsonValueKind::Undefined
            }
        }
    }
}

/// `JsonValueKind`: what a [`JsonElement`](crate::JsonElement) is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum JsonValueKind {
    /// `Undefined`: there is no value: the element is
    /// `JsonElement::default()`.
    #[default]
    Undefined,
    /// `Object`: a JSON object.
    Object,
    /// `Array`: a JSON array.
    Array,
    /// `String`: a JSON string.
    String,
    /// `Number`: a JSON number.
    Number,
    /// `True`: the literal `true`.
    True,
    /// `False`: the literal `false`.
    False,
    /// `Null`: the literal `null`.
    Null,
}

/// `BitStack`: whether each of the containers around a token is an object.
/// Doesn't allocate for the first 64.
#[derive(Debug, Clone, Default)]
pub(crate) struct Containers {
    /// The innermost ones, the last in the lowest bit.
    bits: u64,
    /// The 64 before those, and so on.
    outer: Vec<u64>,
    depth: usize,
}

impl Containers {
    #[inline]
    pub(crate) fn depth(&self) -> usize {
        self.depth
    }

    #[inline]
    pub(crate) fn push(&mut self, is_object: bool) {
        if self.depth > 0 && self.depth % 64 == 0 {
            self.outer.push(self.bits);
        }
        self.bits = self.bits << 1 | u64::from(is_object);
        self.depth += 1;
    }

    /// Does nothing if there is none.
    #[inline]
    pub(crate) fn pop(&mut self) {
        if self.depth == 0 {
            return;
        }
        self.depth -= 1;
        self.bits >>= 1;
        if self.depth > 0 && self.depth % 64 == 0 {
            self.bits = self.outer.pop().unwrap_or_default();
        }
    }

    /// Whether the innermost one is an object.
    #[inline]
    pub(crate) fn in_object(&self) -> bool {
        self.depth > 0 && self.bits & 1 == 1
    }

    /// Whether the innermost one is an array.
    #[inline]
    pub(crate) fn in_array(&self) -> bool {
        self.depth > 0 && self.bits & 1 == 0
    }
}

#[cfg(test)]
mod tests {
    use super::Containers;

    #[test]
    fn containers() {
        let is_object = |i: usize| i % 3 == 0 || i % 64 == 1;
        let mut containers = Containers::default();
        for i in 0..300 {
            containers.push(is_object(i));
            assert_eq!((containers.depth(), containers.in_object()), (i + 1, is_object(i)));
        }
        for i in (0..300).rev() {
            assert_eq!((containers.in_object(), containers.in_array()), (is_object(i), !is_object(i)), "{i}");
            containers.pop();
        }
        containers.pop();
        assert_eq!((containers.depth(), containers.in_object(), containers.in_array()), (0, false, false));
    }
}
