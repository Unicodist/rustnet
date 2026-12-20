//! `System.Version`.

use std::fmt::{self, Write as _};
use std::str::FromStr;

use crate::globalization::IFormatProvider;
use crate::{Exception, ExceptionKind, IFormattable, IParsable, Result};

/// `System.Version`: a `major.minor[.build[.revision]]` version number.
///
/// Unset build and revision components are `-1`, and compare lower than any
/// set value, as in .NET (`1.2 < 1.2.0`).
///
/// ```
/// use rustnet_system::Version;
///
/// let v = Version::parse("1.2.3")?;
/// assert_eq!((v.major(), v.minor(), v.build(), v.revision()), (1, 2, 3, -1));
/// assert!(v > Version::new(1, 2)?);
/// assert_eq!(v.to_string(), "1.2.3");
/// assert_eq!(v.to_string_fields(2)?, "1.2");
/// # Ok::<(), rustnet_system::Exception>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    major: i32,
    minor: i32,
    build: i32,
    revision: i32,
}

impl Default for Version {
    /// `new Version()`: `0.0`.
    fn default() -> Self {
        Version { major: 0, minor: 0, build: -1, revision: -1 }
    }
}

fn check(name: &str, value: i32) -> Result<i32> {
    if value < 0 {
        return Err(Exception::argument_out_of_range(
            name,
            format!("{name} ('{value}') must be a non-negative value."),
        ));
    }
    Ok(value)
}

impl Version {
    /// `new Version(major, minor)`. Fails with
    /// `ArgumentOutOfRangeException` if a component is negative.
    pub fn new(major: i32, minor: i32) -> Result<Version> {
        Ok(Version { major: check("major", major)?, minor: check("minor", minor)?, build: -1, revision: -1 })
    }

    /// `new Version(major, minor)` for components known at compile time, so
    /// versions can be constants (`HttpVersion.Version11`). Unsigned
    /// components can't be negative, so this can't fail.
    pub const fn from_major_minor(major: u16, minor: u16) -> Version {
        Version { major: major as i32, minor: minor as i32, build: -1, revision: -1 }
    }

    /// `new Version(major, minor, build)`.
    pub fn with_build(major: i32, minor: i32, build: i32) -> Result<Version> {
        Ok(Version { build: check("build", build)?, ..Version::new(major, minor)? })
    }

    /// `new Version(major, minor, build, revision)`.
    pub fn with_revision(major: i32, minor: i32, build: i32, revision: i32) -> Result<Version> {
        Ok(Version { revision: check("revision", revision)?, ..Version::with_build(major, minor, build)? })
    }

    /// Builds a version from components already known to be valid
    /// (non-negative, or `-1` for an unset build or revision).
    pub(crate) const fn from_parts(major: i32, minor: i32, build: i32, revision: i32) -> Version {
        Version { major, minor, build, revision }
    }

    /// `Major`.
    pub const fn major(&self) -> i32 {
        self.major
    }

    /// `Minor`.
    pub const fn minor(&self) -> i32 {
        self.minor
    }

    /// `Build`: `-1` when unset.
    pub const fn build(&self) -> i32 {
        self.build
    }

    /// `Revision`: `-1` when unset.
    pub const fn revision(&self) -> i32 {
        self.revision
    }

    /// `MajorRevision`: the high 16 bits of the revision.
    pub const fn major_revision(&self) -> i16 {
        (self.revision >> 16) as i16
    }

    /// `MinorRevision`: the low 16 bits of the revision.
    pub const fn minor_revision(&self) -> i16 {
        (self.revision & 0xFFFF) as i16
    }

    /// `CompareTo(value)`: -1, 0 or 1.
    pub fn compare_to(&self, value: &Version) -> i32 {
        self.cmp(value) as i32
    }

    fn default_field_count(&self) -> usize {
        if self.build == -1 {
            2
        } else if self.revision == -1 {
            3
        } else {
            4
        }
    }

    /// `ToString(fieldCount)`: the first `field_count` components. Fails
    /// with `ArgumentException` if that asks for more components than are
    /// set, or more than 4.
    pub fn to_string_fields(&self, field_count: usize) -> Result<String> {
        let mut s = String::with_capacity(16);
        self.write_fields(&mut s, field_count)?;
        Ok(s)
    }

    /// `TryFormat(destination, fieldCount)`: appends the first `field_count`
    /// components.
    pub fn write_fields(&self, destination: &mut String, field_count: usize) -> Result<()> {
        let upper = match field_count {
            5.. => Some("4"),
            3.. if self.build == -1 => Some("2"),
            4 if self.revision == -1 => Some("3"),
            _ => None,
        };
        if let Some(upper) = upper {
            return Err(Exception::argument("fieldCount", format!("Argument must be between 0 and {upper}.")));
        }
        let parts = [self.major, self.minor, self.build, self.revision];
        for (i, part) in parts[..field_count].iter().enumerate() {
            if i != 0 {
                destination.push('.');
            }
            write!(destination, "{part}").expect("writing to a String cannot fail");
        }
        Ok(())
    }

    /// `Version.Parse(input)`: two to four non-negative integers separated
    /// by `.`; each may have white space and a sign around it, as .NET's
    /// `NumberStyles.Integer` allows.
    ///
    /// Fails with `ArgumentException` for the wrong number of components,
    /// `ArgumentOutOfRangeException` for a negative one, `OverflowException`
    /// when one exceeds `i32::MAX`, and `FormatException` otherwise.
    pub fn parse(input: &str) -> Result<Version> {
        Self::parse_core(input, true).map(|v| v.expect("throwing parse returns a value"))
    }

    /// `Version.TryParse(input)`.
    pub fn try_parse(input: &str) -> Option<Version> {
        Self::parse_core(input, false).ok().flatten()
    }

    fn parse_core(input: &str, throw: bool) -> Result<Option<Version>> {
        let wrong_length = || {
            if throw {
                Err(Exception::argument("input", "Version string portion was too short or too long."))
            } else {
                Ok(None)
            }
        };
        let mut parts = input.split('.');
        let (Some(major), Some(minor)) = (parts.next(), parts.next()) else {
            return wrong_length();
        };
        let build = parts.next();
        let revision = parts.next();
        if parts.next().is_some() {
            return wrong_length();
        }
        let component = |text: &str, name: &str| -> Result<Option<i32>> {
            match <i32 as IParsable>::parse(text) {
                Ok(v) if v >= 0 => Ok(Some(v)),
                _ if !throw => Ok(None),
                Ok(v) => Err(check(name, v).unwrap_err()),
                Err(e) if *e.kind() == ExceptionKind::OverflowException => Err(e),
                Err(_) => Err(Exception::format(format!("The input string '{input}' was not in a correct format."))),
            }
        };
        // .NET names the build and revision components but reports the
        // first two as `input`.
        let Some(major) = component(major, "input")? else { return Ok(None) };
        let Some(minor) = component(minor, "input")? else { return Ok(None) };
        let mut version = Version { major, minor, build: -1, revision: -1 };
        if let Some(build) = build {
            let Some(build) = component(build, "build")? else { return Ok(None) };
            version.build = build;
            if let Some(revision) = revision {
                let Some(revision) = component(revision, "revision")? else { return Ok(None) };
                version.revision = revision;
            }
        }
        Ok(Some(version))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parts = [self.major, self.minor, self.build, self.revision];
        for (i, part) in parts[..self.default_field_count()].iter().enumerate() {
            if i != 0 {
                f.write_str(".")?;
            }
            write!(f, "{part}")?;
        }
        Ok(())
    }
}

impl FromStr for Version {
    type Err = Exception;
    fn from_str(s: &str) -> Result<Self> {
        Version::parse(s)
    }
}

impl IFormattable for Version {
    /// .NET ignores the format and provider for `Version`.
    fn format_to(
        &self,
        destination: &mut String,
        _format: &str,
        _provider: Option<&dyn IFormatProvider>,
    ) -> Result<()> {
        self.write_fields(destination, self.default_field_count())
    }
}

impl IParsable for Version {
    fn parse_provider(s: &str, _provider: Option<&dyn IFormatProvider>) -> Result<Self> {
        Version::parse(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn construction_and_components() {
        let x = Version::with_revision(1, 2, 3, 0x0005_0007).unwrap();
        assert_eq!((x.major(), x.minor(), x.build(), x.revision()), (1, 2, 3, 0x0005_0007));
        assert_eq!((x.major_revision(), x.minor_revision()), (5, 7));
        assert_eq!(Version::default().to_string(), "0.0");
        let e = Version::with_build(1, 2, -1).unwrap_err();
        assert_eq!(*e.kind(), ExceptionKind::ArgumentOutOfRangeException);
        assert_eq!(e.param_name(), Some("build"));
        assert!(Version::new(-1, 0).is_err());
    }

    #[test]
    fn ordering_matches_dotnet() {
        assert!(v("1.2") < v("1.2.0"));
        assert!(v("1.2.0") < v("1.2.0.0"));
        assert!(v("1.10") > v("1.9"));
        assert_eq!(v("1.2.3").compare_to(&v("1.2.3")), 0);
        assert_eq!(v("2.0").compare_to(&v("1.9.9.9")), 1);
        assert_eq!(v("1.0").compare_to(&v("1.0.0")), -1);
    }

    #[test]
    fn formatting() {
        assert_eq!(v("1.2.3.4").to_string(), "1.2.3.4");
        assert_eq!(v("1.2.3.4").to_string_fields(0).unwrap(), "");
        assert_eq!(v("1.2.3.4").to_string_fields(3).unwrap(), "1.2.3");
        let e = v("1.2").to_string_fields(3).unwrap_err();
        assert_eq!(*e.kind(), ExceptionKind::ArgumentException);
        assert_eq!(e.message(), "Argument must be between 0 and 2. (Parameter 'fieldCount')");
        assert!(v("1.2.3").to_string_fields(4).is_err());
        assert!(v("1.2.3.4").to_string_fields(5).is_err());
        assert_eq!(v("1.2.3").to_string_format("anything").unwrap(), "1.2.3");
    }

    #[test]
    fn parsing() {
        assert_eq!(v(" 1 . +2 .3"), Version::with_build(1, 2, 3).unwrap());
        assert_eq!("10.20.30.40".parse::<Version>().unwrap().revision(), 40);
        let e = Version::parse("1").unwrap_err();
        assert_eq!(*e.kind(), ExceptionKind::ArgumentException);
        assert_eq!(e.message(), "Version string portion was too short or too long. (Parameter 'input')");
        assert!(Version::parse("1.2.3.4.5").is_err());
        let e = Version::parse("1.x").unwrap_err();
        assert_eq!(*e.kind(), ExceptionKind::FormatException);
        assert_eq!(e.message(), "The input string '1.x' was not in a correct format.");
        assert!(Version::parse("1.").is_err());
        let e = Version::parse("1.2.-3").unwrap_err();
        assert_eq!(*e.kind(), ExceptionKind::ArgumentOutOfRangeException);
        assert_eq!(e.param_name(), Some("build"));
        let e = Version::parse("1.99999999999").unwrap_err();
        assert_eq!(*e.kind(), ExceptionKind::OverflowException);
        assert_eq!(Version::try_parse("1.2.3"), Some(v("1.2.3")));
        assert_eq!(Version::try_parse("1.-2"), None);
        assert_eq!(Version::try_parse(""), None);
    }
}
