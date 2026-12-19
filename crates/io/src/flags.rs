//! A small `[Flags]` enum generator, so the I/O flag types behave like their
//! .NET counterparts (`|`, `&`, `HasFlag`) without an extra dependency.

macro_rules! dotnet_flags {
    (
        $(#[$meta:meta])*
        pub struct $name:ident: $repr:ty {
            $(
                $(#[$fmeta:meta])*
                const $flag:ident = $value:expr;
            )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
        pub struct $name($repr);

        impl $name {
            $(
                $(#[$fmeta])*
                pub const $flag: $name = $name($value);
            )*

            /// The underlying numeric value, as in `(int)value` in C#.
            pub const fn bits(self) -> $repr {
                self.0
            }

            /// A value from raw bits. Unknown bits are kept, as a C# cast would.
            pub const fn from_bits(bits: $repr) -> Self {
                $name(bits)
            }

            /// `HasFlag(flag)`: whether every bit of `flag` is set.
            pub const fn has_flag(self, flag: $name) -> bool {
                self.0 & flag.0 == flag.0
            }

            /// Whether no bit is set.
            pub const fn is_empty(self) -> bool {
                self.0 == 0
            }

            /// Whether any bit of `other` is set.
            pub const fn intersects(self, other: $name) -> bool {
                self.0 & other.0 != 0
            }

            /// Sets or clears the bits of `flag`.
            pub fn set(&mut self, flag: $name, on: bool) {
                if on {
                    self.0 |= flag.0;
                } else {
                    self.0 &= !flag.0;
                }
            }

            const NAMED: &'static [(&'static str, $repr)] = &[$((stringify!($flag), $value)),*];
        }

        impl ::core::ops::BitOr for $name {
            type Output = $name;
            fn bitor(self, rhs: $name) -> $name {
                $name(self.0 | rhs.0)
            }
        }

        impl ::core::ops::BitOrAssign for $name {
            fn bitor_assign(&mut self, rhs: $name) {
                self.0 |= rhs.0;
            }
        }

        impl ::core::ops::BitAnd for $name {
            type Output = $name;
            fn bitand(self, rhs: $name) -> $name {
                $name(self.0 & rhs.0)
            }
        }

        impl ::core::ops::BitAndAssign for $name {
            fn bitand_assign(&mut self, rhs: $name) {
                self.0 &= rhs.0;
            }
        }

        impl ::core::ops::BitXor for $name {
            type Output = $name;
            fn bitxor(self, rhs: $name) -> $name {
                $name(self.0 ^ rhs.0)
            }
        }

        impl ::core::ops::Not for $name {
            type Output = $name;
            fn not(self) -> $name {
                $name(!self.0)
            }
        }

        impl ::core::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                ::core::fmt::Display::fmt(self, f)
            }
        }

        impl ::core::fmt::Display for $name {
            /// Formats like .NET's `Enum.ToString()` for flags: `ReadOnly, Hidden`.
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                if let Some((name, _)) = Self::NAMED.iter().find(|(_, v)| *v == self.0) {
                    return f.write_str(&$crate::flags::to_pascal_case(name));
                }
                let mut rest = self.0;
                let mut first = true;
                for (name, value) in Self::NAMED.iter() {
                    if *value != 0 && rest & *value == *value && value.count_ones() == 1 {
                        rest &= !*value;
                        if !first {
                            f.write_str(", ")?;
                        }
                        first = false;
                        f.write_str(&$crate::flags::to_pascal_case(name))?;
                    }
                }
                if rest != 0 || first {
                    if !first {
                        f.write_str(", ")?;
                    }
                    write!(f, "{}", rest)?;
                }
                Ok(())
            }
        }
    };
}

/// `READ_ONLY` -> `ReadOnly`.
pub(crate) fn to_pascal_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for word in name.split('_') {
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            out.push(first);
            out.extend(chars.map(|c| c.to_ascii_lowercase()));
        }
    }
    out
}

pub(crate) use dotnet_flags;
