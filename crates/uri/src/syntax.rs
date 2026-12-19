//! The scheme table: .NET's built-in `UriParser`s and their syntax flags.

pub(crate) mod flags {
    pub(crate) const MUST_HAVE_AUTHORITY: u32 = 0x1;
    pub(crate) const OPTIONAL_AUTHORITY: u32 = 0x2;
    pub(crate) const MAY_HAVE_USER_INFO: u32 = 0x4;
    pub(crate) const MAY_HAVE_PORT: u32 = 0x8;
    pub(crate) const MAY_HAVE_PATH: u32 = 0x10;
    pub(crate) const MAY_HAVE_QUERY: u32 = 0x20;
    pub(crate) const MAY_HAVE_FRAGMENT: u32 = 0x40;
    pub(crate) const ALLOW_EMPTY_HOST: u32 = 0x80;
    pub(crate) const ALLOW_UNC_HOST: u32 = 0x100;
    pub(crate) const ALLOW_DNS_HOST: u32 = 0x200;
    pub(crate) const ALLOW_IPV4_HOST: u32 = 0x400;
    pub(crate) const ALLOW_IPV6_HOST: u32 = 0x800;
    pub(crate) const ALLOW_AN_INTERNET_HOST: u32 = ALLOW_DNS_HOST | ALLOW_IPV4_HOST | ALLOW_IPV6_HOST;
    pub(crate) const ALLOW_ANY_OTHER_HOST: u32 = 0x1000;
    pub(crate) const FILE_LIKE_URI: u32 = 0x2000;
    pub(crate) const MAIL_TO_LIKE_URI: u32 = 0x4000;
    pub(crate) const V1_UNKNOWN_URI: u32 = 0x10000;
    pub(crate) const ALLOW_DOS_PATH: u32 = 0x100000;
    pub(crate) const PATH_IS_ROOTED: u32 = 0x200000;
    pub(crate) const CONVERT_PATH_SLASHES: u32 = 0x400000;
    pub(crate) const COMPRESS_PATH: u32 = 0x800000;
    pub(crate) const CANONICALIZE_AS_FILE_PATH: u32 = 0x1000000;
    pub(crate) const UNESCAPE_DOTS_AND_SLASHES: u32 = 0x2000000;
    pub(crate) const ALLOW_IDN: u32 = 0x4000000;
    pub(crate) const ALLOW_IRI_PARSING: u32 = 0x10000000;
}

use flags::*;

const UNKNOWN_V1: u32 = V1_UNKNOWN_URI
    | OPTIONAL_AUTHORITY
    | MAY_HAVE_USER_INFO
    | MAY_HAVE_PORT
    | MAY_HAVE_PATH
    | MAY_HAVE_QUERY
    | MAY_HAVE_FRAGMENT
    | ALLOW_EMPTY_HOST
    | ALLOW_UNC_HOST
    | ALLOW_AN_INTERNET_HOST
    | PATH_IS_ROOTED
    | ALLOW_DOS_PATH
    | CONVERT_PATH_SLASHES
    | COMPRESS_PATH
    | ALLOW_IDN
    | ALLOW_IRI_PARSING;

const HTTP: u32 = MUST_HAVE_AUTHORITY
    | MAY_HAVE_USER_INFO
    | MAY_HAVE_PORT
    | MAY_HAVE_PATH
    | MAY_HAVE_QUERY
    | MAY_HAVE_FRAGMENT
    | ALLOW_UNC_HOST
    | ALLOW_AN_INTERNET_HOST
    | PATH_IS_ROOTED
    | CONVERT_PATH_SLASHES
    | COMPRESS_PATH
    | CANONICALIZE_AS_FILE_PATH
    | ALLOW_IDN
    | ALLOW_IRI_PARSING;

const FTP: u32 = HTTP & !MAY_HAVE_QUERY;

const FILE: u32 = MUST_HAVE_AUTHORITY
    | ALLOW_EMPTY_HOST
    | ALLOW_UNC_HOST
    | ALLOW_AN_INTERNET_HOST
    | MAY_HAVE_PATH
    | MAY_HAVE_FRAGMENT
    | MAY_HAVE_QUERY
    | FILE_LIKE_URI
    | PATH_IS_ROOTED
    | ALLOW_DOS_PATH
    | CONVERT_PATH_SLASHES
    | COMPRESS_PATH
    | CANONICALIZE_AS_FILE_PATH
    | UNESCAPE_DOTS_AND_SLASHES
    | ALLOW_IDN
    | ALLOW_IRI_PARSING;

const UNIX_FILE: u32 = FILE & !CONVERT_PATH_SLASHES;

const VSMACROS: u32 = MUST_HAVE_AUTHORITY
    | ALLOW_EMPTY_HOST
    | ALLOW_UNC_HOST
    | ALLOW_AN_INTERNET_HOST
    | MAY_HAVE_PATH
    | MAY_HAVE_FRAGMENT
    | FILE_LIKE_URI
    | ALLOW_DOS_PATH
    | CONVERT_PATH_SLASHES
    | COMPRESS_PATH
    | CANONICALIZE_AS_FILE_PATH
    | UNESCAPE_DOTS_AND_SLASHES
    | ALLOW_IDN
    | ALLOW_IRI_PARSING;

const GOPHER: u32 = MUST_HAVE_AUTHORITY
    | MAY_HAVE_USER_INFO
    | MAY_HAVE_PORT
    | MAY_HAVE_PATH
    | MAY_HAVE_FRAGMENT
    | ALLOW_UNC_HOST
    | ALLOW_AN_INTERNET_HOST
    | PATH_IS_ROOTED
    | ALLOW_IDN
    | ALLOW_IRI_PARSING;

const NEWS: u32 = MAY_HAVE_PATH | MAY_HAVE_FRAGMENT | ALLOW_IRI_PARSING;

const NNTP: u32 = GOPHER;
const TELNET: u32 = GOPHER;

const LDAP: u32 = MUST_HAVE_AUTHORITY
    | ALLOW_EMPTY_HOST
    | ALLOW_UNC_HOST
    | ALLOW_AN_INTERNET_HOST
    | MAY_HAVE_USER_INFO
    | MAY_HAVE_PORT
    | MAY_HAVE_PATH
    | MAY_HAVE_QUERY
    | MAY_HAVE_FRAGMENT
    | PATH_IS_ROOTED
    | ALLOW_IDN
    | ALLOW_IRI_PARSING;

const MAILTO: u32 = ALLOW_EMPTY_HOST
    | ALLOW_UNC_HOST
    | ALLOW_AN_INTERNET_HOST
    | MAY_HAVE_USER_INFO
    | MAY_HAVE_PORT
    | MAY_HAVE_PATH
    | MAY_HAVE_FRAGMENT
    | MAY_HAVE_QUERY
    | MAIL_TO_LIKE_URI
    | ALLOW_IDN
    | ALLOW_IRI_PARSING;

const NET_PIPE: u32 = MUST_HAVE_AUTHORITY
    | MAY_HAVE_PATH
    | MAY_HAVE_QUERY
    | MAY_HAVE_FRAGMENT
    | ALLOW_AN_INTERNET_HOST
    | PATH_IS_ROOTED
    | CONVERT_PATH_SLASHES
    | COMPRESS_PATH
    | CANONICALIZE_AS_FILE_PATH
    | UNESCAPE_DOTS_AND_SLASHES
    | ALLOW_IDN
    | ALLOW_IRI_PARSING;

const NET_TCP: u32 = NET_PIPE | MAY_HAVE_PORT;

/// No default port (`UriParser.NoDefaultPort`).
pub(crate) const NO_DEFAULT_PORT: i32 = -1;

/// A scheme's parsing rules (.NET's `UriParser`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Syntax {
    /// The built-in parser's index, or `None` for an unknown scheme.
    id: Option<u8>,
    name: SchemeName,
    pub(crate) default_port: i32,
    pub(crate) flags: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SchemeName {
    Static(&'static str),
    Owned(std::sync::Arc<str>),
}

const BUILT_IN: [(&str, i32, u32); 17] = [
    ("http", 80, HTTP),
    ("https", 443, HTTP),
    ("ws", 80, HTTP),
    ("wss", 443, HTTP),
    ("ftp", 21, FTP),
    ("file", NO_DEFAULT_PORT, FILE),
    ("gopher", 70, GOPHER),
    ("nntp", 119, NNTP),
    ("news", NO_DEFAULT_PORT, NEWS),
    ("mailto", 25, MAILTO),
    ("uuid", NO_DEFAULT_PORT, NEWS),
    ("telnet", 23, TELNET),
    ("ldap", 389, LDAP),
    ("net.tcp", 808, NET_TCP),
    ("net.pipe", NO_DEFAULT_PORT, NET_PIPE),
    ("vsmacros", NO_DEFAULT_PORT, VSMACROS),
    // Index 16: the file parser for Unix paths (no backslash conversion).
    ("file", NO_DEFAULT_PORT, UNIX_FILE),
];

const UNIX_FILE_INDEX: u8 = 16;

/// The most characters a scheme may have (`SchemeLengthLimit`).
pub(crate) const SCHEME_LENGTH_LIMIT: usize = 1024;

impl Syntax {
    fn built_in(index: u8) -> Self {
        let (name, default_port, flags) = BUILT_IN[usize::from(index)];
        Syntax { id: Some(index), name: SchemeName::Static(name), default_port, flags }
    }

    pub(crate) fn http() -> Self {
        Self::built_in(0)
    }

    pub(crate) fn https() -> Self {
        Self::built_in(1)
    }

    pub(crate) fn file() -> Self {
        Self::built_in(5)
    }

    pub(crate) fn unix_file() -> Self {
        Self::built_in(UNIX_FILE_INDEX)
    }

    /// `UriParser.GetSyntax`: a built-in scheme, by its lower-case name.
    pub(crate) fn find_built_in(lower: &str) -> Option<Self> {
        BUILT_IN[..16].iter().position(|(name, _, _)| *name == lower).map(|i| Self::built_in(i as u8))
    }

    /// `FindOrFetchAsUnknownV1Syntax`.
    pub(crate) fn find_or_unknown(lower: String) -> Self {
        Self::find_built_in(&lower).unwrap_or_else(|| Syntax {
            id: None,
            name: SchemeName::Owned(lower.into()),
            default_port: NO_DEFAULT_PORT,
            flags: UNKNOWN_V1,
        })
    }

    pub(crate) fn scheme_name(&self) -> &str {
        match &self.name {
            SchemeName::Static(s) => s,
            SchemeName::Owned(s) => s,
        }
    }

    pub(crate) fn in_fact(&self, f: u32) -> bool {
        self.flags & f != 0
    }

    pub(crate) fn not_any(&self, f: u32) -> bool {
        self.flags & f == 0
    }

    pub(crate) fn is_all_set(&self, f: u32) -> bool {
        self.flags & f == f
    }

    pub(crate) fn is_file_scheme(&self) -> bool {
        self.scheme_name() == "file"
    }
}
