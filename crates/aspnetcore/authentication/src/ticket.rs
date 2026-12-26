//! `TicketSerializer` and `TicketDataFormat`

use crate::{AuthenticationProperties, AuthenticationTicket};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rustnet_aspnetcore_data_protection::IDataProtector;
use rustnet_security_claims::{Claim, ClaimValueTypes, ClaimsIdentity, ClaimsPrincipal};
use rustnet_system::Result;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// `ISecureDataFormat<TData>`: turns a value into text that a client can keep,
/// but neither read nor change.
pub trait ISecureDataFormat<T>: Send + Sync {
    /// `Protect(data)`
    fn protect(&self, data: &T) -> Result<String>;

    /// `Unprotect(protectedText)`: `None` if [`protect`](Self::protect) didn't
    /// make this text.
    fn unprotect(&self, protected_text: &str) -> Option<T>;
}

/// `TicketDataFormat`: an [`AuthenticationTicket`] as protected text, in the
/// format of ASP.NET Core.
pub struct TicketDataFormat {
    protector: Arc<dyn IDataProtector>,
}

impl TicketDataFormat {
    /// `new TicketDataFormat(protector)`
    pub fn new(protector: Arc<dyn IDataProtector>) -> Self {
        Self { protector }
    }
}

impl ISecureDataFormat<AuthenticationTicket> for TicketDataFormat {
    fn protect(&self, data: &AuthenticationTicket) -> Result<String> {
        Ok(URL_SAFE_NO_PAD.encode(self.protector.protect(&TicketSerializer.serialize(data)?)?))
    }

    fn unprotect(&self, protected_text: &str) -> Option<AuthenticationTicket> {
        let data = URL_SAFE_NO_PAD.decode(protected_text).ok()?;
        TicketSerializer.deserialize(&self.protector.unprotect(&data).ok()?)
    }
}

impl fmt::Debug for TicketDataFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TicketDataFormat")
    }
}

/// `TicketSerializer`: an [`AuthenticationTicket`] as bytes, in the format of
/// ASP.NET Core, for example to keep it in a database. The bytes aren't
/// protected.
///
/// Dates are kept in whole seconds. What only .NET's claims have is ignored
/// in its tickets: their `OriginalIssuer` and `Properties`, and the `Actor`
/// and `BootstrapContext` of an identity.
#[derive(Debug, Clone, Copy, Default)]
pub struct TicketSerializer;

const TICKET_VERSION: i32 = 5;
const PROPERTIES_VERSION: i32 = 1;
/// Stands for the default value of a field.
const DEFAULT: &str = "\0";
/// How deep `Actor`s can be nested.
const MAX_ACTORS: usize = 16;

impl TicketSerializer {
    /// `Serialize(ticket)`
    pub fn serialize(&self, ticket: &AuthenticationTicket) -> Result<Vec<u8>> {
        let mut writer = Writer(Vec::with_capacity(512));
        writer.i32(TICKET_VERSION);
        writer.string(ticket.authentication_scheme());
        let identities = ticket.principal().identities();
        writer.i32(identities.len() as i32);
        for identity in identities {
            writer.string(identity.authentication_type().unwrap_or_default());
            writer.string_or(identity.name_claim_type(), ClaimsIdentity::DEFAULT_NAME_CLAIM_TYPE);
            writer.string_or(identity.role_claim_type(), ClaimsIdentity::DEFAULT_ROLE_CLAIM_TYPE);
            writer.i32(identity.claims().count() as i32);
            for claim in identity.claims() {
                writer.string_or(claim.claim_type(), identity.name_claim_type());
                writer.string(claim.value());
                writer.string_or(claim.value_type(), ClaimValueTypes::STRING);
                writer.string_or(claim.issuer(), Claim::DEFAULT_ISSUER);
                writer.string(DEFAULT); // OriginalIssuer
                writer.i32(0); // Properties
            }
            writer.0.push(0); // BootstrapContext
            writer.0.push(0); // Actor
        }
        let items = ticket.properties().to_items()?;
        writer.i32(PROPERTIES_VERSION);
        writer.i32(items.len() as i32);
        for (key, value) in &items {
            writer.string(key);
            writer.string(value);
        }
        Ok(writer.0)
    }

    /// `Deserialize(data)`: `None` if this isn't a ticket, or one of another
    /// version of the format.
    pub fn deserialize(&self, data: &[u8]) -> Option<AuthenticationTicket> {
        let mut reader = Reader(data);
        if reader.i32()? != TICKET_VERSION {
            return None;
        }
        let scheme = reader.string()?;
        let mut identities = Vec::new();
        for _ in 0..reader.count()? {
            identities.push(reader.identity(MAX_ACTORS)?);
        }
        if reader.i32()? != PROPERTIES_VERSION {
            return None;
        }
        let mut items = BTreeMap::new();
        for _ in 0..reader.count()? {
            items.insert(reader.string()?.to_owned(), reader.string()?.to_owned());
        }
        let principal = ClaimsPrincipal::from_identities(identities);
        Some(AuthenticationTicket::with_properties(principal, AuthenticationProperties::from_items(items), scheme))
    }
}

/// `BinaryWriter`
struct Writer(Vec<u8>);

impl Writer {
    fn i32(&mut self, value: i32) {
        self.0.extend(value.to_le_bytes());
    }

    fn string(&mut self, value: &str) {
        let mut length = value.len();
        while length >= 0x80 {
            self.0.push(length as u8 | 0x80);
            length >>= 7;
        }
        self.0.push(length as u8);
        self.0.extend(value.as_bytes());
    }

    fn string_or(&mut self, value: &str, default: &str) {
        self.string(if value == default { DEFAULT } else { value });
    }
}

/// `BinaryReader`: `None` at the end of the data.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(bytes)
    }

    fn i32(&mut self) -> Option<i32> {
        self.bytes(4)?.try_into().ok().map(i32::from_le_bytes)
    }

    fn count(&mut self) -> Option<u32> {
        self.i32()?.try_into().ok()
    }

    fn bool(&mut self) -> Option<bool> {
        Some(self.bytes(1)?[0] != 0)
    }

    fn string(&mut self) -> Option<&'a str> {
        let mut length = 0_usize;
        for shift in (0..35).step_by(7) {
            let byte = self.bytes(1)?[0];
            length |= usize::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return std::str::from_utf8(self.bytes(length)?).ok();
            }
        }
        None
    }

    fn string_or(&mut self, default: &'static str) -> Option<std::borrow::Cow<'static, str>> {
        let value = self.string()?;
        // Most are the default, which needs no memory.
        Some(if value == DEFAULT || value == default { default.into() } else { value.to_owned().into() })
    }

    fn identity(&mut self, max_actors: usize) -> Option<ClaimsIdentity> {
        let authentication_type = self.string()?.to_owned();
        let name_type = self.string_or(ClaimsIdentity::DEFAULT_NAME_CLAIM_TYPE)?;
        let role_type = self.string_or(ClaimsIdentity::DEFAULT_ROLE_CLAIM_TYPE)?;
        let mut claims = Vec::new();
        for _ in 0..self.count()? {
            let claim_type = match self.string()? {
                DEFAULT => name_type.clone(),
                claim_type => claim_type.to_owned().into(),
            };
            let claim = Claim::new(claim_type, self.string()?)
                .with_value_type(self.string_or(ClaimValueTypes::STRING)?)
                .with_issuer(self.string_or(Claim::DEFAULT_ISSUER)?);
            self.string()?; // OriginalIssuer
            for _ in 0..self.count()? {
                self.string()?;
                self.string()?;
            }
            claims.push(claim);
        }
        if self.bool()? {
            self.string()?; // BootstrapContext
        }
        if self.bool()? {
            self.identity(max_actors.checked_sub(1)?)?;
        }
        Some(ClaimsIdentity::with_types(claims, authentication_type, name_type, role_type))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnet_aspnetcore_data_protection::{EphemeralDataProtectionProvider, IDataProtectionProvider};
    use rustnet_security_claims::ClaimTypes;
    use rustnet_system::DateTimeOffset;

    fn ticket() -> AuthenticationTicket {
        let ada = ClaimsIdentity::with_types(
            [
                Claim::new("sub", "42").with_value_type(ClaimValueTypes::INTEGER).with_issuer("login"),
                Claim::new("name", "Ada é"),
                Claim::new("bio", "x".repeat(20_000)),
            ],
            "Password",
            "name",
            "role",
        );
        let other = ClaimsIdentity::new([Claim::new(ClaimTypes::NAME, "Other")], "");
        let mut properties = AuthenticationProperties::new();
        properties.items.insert("tenant".into(), "7".into());
        properties.issued_utc = Some(DateTimeOffset::from_unix_time_seconds(1_800_000_000).unwrap());
        properties.expires_utc = Some(DateTimeOffset::from_unix_time_seconds(1_800_000_600).unwrap());
        properties.is_persistent = true;
        properties.allow_refresh = Some(false);
        properties.redirect_uri = Some("/home".into());
        properties.store_tokens([("refresh_token", "r"), ("access_token", "a")]);
        AuthenticationTicket::with_properties(ClaimsPrincipal::from_identities([ada, other]), properties, "Cookies")
    }

    #[test]
    fn a_ticket_survives() {
        let ticket = ticket();
        let data = TicketSerializer.serialize(&ticket).unwrap();
        let read = TicketSerializer.deserialize(&data).unwrap();
        assert_eq!(read.principal(), ticket.principal());
        assert_eq!(read.properties(), ticket.properties());
        assert_eq!(read.authentication_scheme(), "Cookies");
    }

    #[test]
    fn damaged_data_is_no_ticket() {
        let data = TicketSerializer.serialize(&ticket()).unwrap();
        for length in 0..data.len() {
            assert!(TicketSerializer.deserialize(&data[..length]).is_none(), "{length}");
        }
        // Counts that nothing follows must not reserve memory.
        for bytes in [[0xFF; 4], [0xFF, 0xFF, 0xFF, 0x7F]] {
            let mut data = TicketSerializer.serialize(&ticket()).unwrap();
            data[12..16].copy_from_slice(&bytes);
            assert!(TicketSerializer.deserialize(&data).is_none());
        }
        let mut newer = data;
        newer[0] = 6;
        assert!(TicketSerializer.deserialize(&newer).is_none());
    }

    #[test]
    fn unreadable_properties() {
        let items = [(".expires", "soon"), (".refresh", " TRUE "), (".TokenNames", "a;b"), (".Token.b", "2")];
        let items = items.map(|(name, value)| (name.to_owned(), value.to_owned()));
        let properties = AuthenticationProperties::from_items(items.into());
        assert_eq!((properties.expires_utc, properties.allow_refresh), (None, Some(true)));
        assert_eq!(properties.get_tokens().collect::<Vec<_>>(), [("b", "2")]);
        assert_eq!(properties.items.into_iter().collect::<Vec<_>>(), [(".expires".to_owned(), "soon".to_owned())]);
    }

    #[test]
    fn only_the_same_protector_reads_it() {
        let provider = EphemeralDataProtectionProvider::new().unwrap();
        let format = TicketDataFormat::new(provider.create_protector("a"));
        let text = format.protect(&ticket()).unwrap();
        assert_eq!(format.unprotect(&text).unwrap().principal(), ticket().principal());
        assert!(TicketDataFormat::new(provider.create_protector("b")).unprotect(&text).is_none());
        assert!(format.unprotect("").is_none() && format.unprotect("not a ticket").is_none());
    }
}
