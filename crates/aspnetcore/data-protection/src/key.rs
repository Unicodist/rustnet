//! `IKey`, and the XML that keys and revocations are stored as.

use crate::AuthenticatedEncryptorConfiguration;
use crate::encryptor::{EncryptionAlgorithm, Encryptor, ValidationAlgorithm};
use crate::errors::cryptographic;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use roxmltree::{Document, Node};
use rustnet_system::globalization::DateTimeStyles;
use rustnet_system::{DateTimeOffset, Exception, Guid, Result};
use std::fmt::{self, Write};
use std::sync::Arc;

/// `IKey`: a key of the key ring. What it is made of can't be read.
#[derive(Clone)]
pub struct Key {
    pub(crate) id: Guid,
    pub(crate) creation_date: DateTimeOffset,
    pub(crate) activation_date: DateTimeOffset,
    pub(crate) expiration_date: DateTimeOffset,
    pub(crate) revoked: bool,
    pub(crate) encryptor: Arc<Encryptor>,
}

impl Key {
    /// `KeyId`
    pub fn key_id(&self) -> Guid {
        self.id
    }

    /// `CreationDate`
    pub fn creation_date(&self) -> DateTimeOffset {
        self.creation_date
    }

    /// `ActivationDate`: when it starts to protect new data.
    pub fn activation_date(&self) -> DateTimeOffset {
        self.activation_date
    }

    /// `ExpirationDate`: when it stops to protect new data. What it
    /// protected can still be read.
    pub fn expiration_date(&self) -> DateTimeOffset {
        self.expiration_date
    }

    /// `IsRevoked`: whether data it protected is refused.
    pub fn is_revoked(&self) -> bool {
        self.revoked
    }

    pub(crate) fn is_expired(&self, now: DateTimeOffset) -> bool {
        self.expiration_date <= now
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Key")
            .field("key_id", &self.id)
            .field("creation_date", &self.creation_date)
            .field("activation_date", &self.activation_date)
            .field("expiration_date", &self.expiration_date)
            .field("is_revoked", &self.revoked)
            .field("algorithms", &self.encryptor)
            .finish()
    }
}

/// Which keys a revocation is about.
#[derive(Debug, PartialEq)]
pub(crate) enum Revoked {
    Key(Guid),
    /// Every key created before this time.
    CreatedBefore(DateTimeOffset),
}

/// A stored XML document.
pub(crate) enum Element {
    Key(Key),
    /// A key that can't be used, and why.
    UnusableKey {
        id: String,
        error: Exception,
    },
    Revocation(Revoked),
    /// The name of an element of another kind.
    Unknown(String),
}

/// What .NET reads a key with.
const DESERIALIZER: &str = "Microsoft.AspNetCore.DataProtection.AuthenticatedEncryption.ConfigurationModel.\
                            AuthenticatedEncryptorDescriptorDeserializer";
const ASSEMBLY: &str = "Microsoft.AspNetCore.DataProtection, Version=10.0.0.0, Culture=neutral, \
                        PublicKeyToken=adb9793829ddae60";

fn date(date: DateTimeOffset) -> Result<String> {
    date.to_universal_time().to_string_format("yyyy-MM-ddTHH:mm:ss.FFFFFFFZ")
}

/// The XML document of a new key, as .NET writes it.
pub(crate) fn write_key(
    (id, creation, activation, expiration): (Guid, DateTimeOffset, DateTimeOffset, DateTimeOffset),
    configuration: AuthenticatedEncryptorConfiguration,
    master_key: &[u8],
) -> Result<String> {
    let encryption = configuration.encryption_algorithm;
    let validation = if encryption.is_gcm() {
        "<!-- AES-GCM includes a 128-bit authentication tag, no extra validation algorithm required. -->".to_owned()
    } else {
        format!(r#"<validation algorithm="{}" />"#, configuration.validation_algorithm.name())
    };
    Ok(format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<key id="{id}" version="1">
  <creationDate>{}</creationDate>
  <activationDate>{}</activationDate>
  <expirationDate>{}</expirationDate>
  <descriptor deserializerType="{DESERIALIZER}, {ASSEMBLY}">
    <descriptor>
      <encryption algorithm="{}" />
      {validation}
      <masterKey p4:requiresEncryption="true" xmlns:p4="http://schemas.asp.net/2015/03/dataProtection">
        <!-- Warning: the key below is in an unencrypted form. -->
        <value>{}</value>
      </masterKey>
    </descriptor>
  </descriptor>
</key>"#,
        date(creation)?,
        date(activation)?,
        date(expiration)?,
        encryption.name(),
        STANDARD.encode(master_key),
    ))
}

/// The XML document of a revocation, as .NET writes it.
pub(crate) fn write_revocation(now: DateTimeOffset, revoked: &Revoked, reason: Option<&str>) -> Result<String> {
    let (date_of, key) = match revoked {
        Revoked::Key(id) => (now, format!(r#"<key id="{id}" />"#)),
        Revoked::CreatedBefore(date) => {
            (*date, "<!-- All keys created before the revocation date are revoked. -->\n  <key id=\"*\" />".to_owned())
        }
    };
    let mut escaped = String::new();
    for c in reason.unwrap_or_default().chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '\t' | '\n' => escaped.push(c),
            '\r' => escaped.push_str("&#xD;"),
            // XML can't hold these.
            '\0'..'\u{20}' | '\u{fffe}' | '\u{ffff}' => write!(escaped, "{}", c.escape_unicode()).expect("a string"),
            c => escaped.push(c),
        }
    }
    Ok(format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<revocation version="1">
  <revocationDate>{}</revocationDate>
  {key}
  <reason>{escaped}</reason>
</revocation>"#,
        date(date_of)?
    ))
}

fn malformed(what: &str) -> Exception {
    cryptographic(format!("The key ring has an element with a missing or malformed {what}."))
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Result<Node<'a, 'i>> {
    node.children().find(|child| child.tag_name().name() == name).ok_or_else(|| malformed(name))
}

fn attribute<'a>(node: Node<'a, '_>, name: &str) -> Result<&'a str> {
    node.attribute(name).ok_or_else(|| malformed(name))
}

fn id_of(node: Node<'_, '_>) -> Result<Guid> {
    Guid::try_parse(attribute(node, "id")?).ok_or_else(|| malformed("id"))
}

fn date_of(node: Node<'_, '_>, name: &str) -> Result<DateTimeOffset> {
    let text = child(node, name)?.text().unwrap_or_default().trim();
    let styles = DateTimeStyles::ASSUME_UNIVERSAL;
    DateTimeOffset::try_parse_styles(text, styles).ok().flatten().ok_or_else(|| malformed(name))
}

/// Reads a stored document. Fails when it can't be told what the document
/// revokes, because that must not go unnoticed.
pub(crate) fn read(document: &str) -> Result<Element> {
    let text = document.trim_start_matches('\u{feff}');
    // The parser's messages can quote the document, which has secrets.
    let document = Document::parse(text).map_err(|error| {
        cryptographic(format!("The key ring has a document that isn't well-formed XML, at {}.", error.pos()))
    })?;
    let root = document.root_element();
    match root.tag_name().name() {
        "key" => Ok(read_key(root).map(Element::Key).unwrap_or_else(|error| Element::UnusableKey {
            id: root.attribute("id").unwrap_or_default().to_owned(),
            error,
        })),
        "revocation" => {
            check_version(root)?;
            let key = child(root, "key")?;
            let revoked = match attribute(key, "id")? {
                "*" => Revoked::CreatedBefore(date_of(root, "revocationDate")?),
                _ => Revoked::Key(id_of(key)?),
            };
            Ok(Element::Revocation(revoked))
        }
        other => Ok(Element::Unknown(other.to_owned())),
    }
}

fn check_version(node: Node<'_, '_>) -> Result<()> {
    if attribute(node, "version")? == "1" { Ok(()) } else { Err(malformed("version")) }
}

fn read_key(node: Node<'_, '_>) -> Result<Key> {
    check_version(node)?;
    let descriptor = child(node, "descriptor")?;
    let deserializer = attribute(descriptor, "deserializerType")?;
    if deserializer.split(',').next() != Some(DESERIALIZER) {
        return Err(Exception::not_supported(format!("Keys of the type '{deserializer}' are not supported.")));
    }
    if let Some(encrypted) = descriptor.descendants().find(|node| node.tag_name().name() == "encryptedSecret") {
        let decryptor = encrypted.attribute("decryptorType").unwrap_or_default();
        return Err(Exception::not_supported(format!(
            "The key is encrypted by '{decryptor}', which is not supported."
        )));
    }
    let descriptor = child(descriptor, "descriptor")?;
    let encryption = attribute(child(descriptor, "encryption")?, "algorithm")?;
    let encryption_algorithm = EncryptionAlgorithm::parse(encryption)
        .ok_or_else(|| Exception::not_supported(format!("The algorithm '{encryption}' is not supported.")))?;
    let validation_algorithm = if encryption_algorithm.is_gcm() {
        ValidationAlgorithm::default()
    } else {
        let validation = attribute(child(descriptor, "validation")?, "algorithm")?;
        ValidationAlgorithm::parse(validation)
            .ok_or_else(|| Exception::not_supported(format!("The algorithm '{validation}' is not supported.")))?
    };
    let value = child(child(descriptor, "masterKey")?, "value")?.text().unwrap_or_default();
    let master_key = STANDARD.decode(value.trim()).map_err(|_| malformed("master key"))?;
    let configuration = AuthenticatedEncryptorConfiguration { encryption_algorithm, validation_algorithm };
    Ok(Key {
        id: id_of(node)?,
        creation_date: date_of(node, "creationDate")?,
        activation_date: date_of(node, "activationDate")?,
        expiration_date: date_of(node, "expirationDate")?,
        revoked: false,
        encryptor: Arc::new(Encryptor::new(configuration, &master_key)?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTimeOffset {
        DateTimeOffset::parse(text).unwrap()
    }

    fn document() -> (Guid, String) {
        let id = Guid::new_guid();
        let dates =
            (id, at("2026-01-02T03:04:05.1234567Z"), at("2026-01-03T00:00:00+05:45"), at("2026-04-01T00:00:00Z"));
        (id, write_key(dates, AuthenticatedEncryptorConfiguration::default(), &[7; 64]).unwrap())
    }

    #[test]
    fn a_key_can_be_read_back() {
        let (id, document) = document();
        for document in [document.clone(), format!("\u{feff}{document}")] {
            let Element::Key(key) = read(&document).unwrap() else { panic!("not a key") };
            assert_eq!(key.key_id(), id);
            assert_eq!(key.creation_date(), at("2026-01-02T03:04:05.1234567Z"));
            assert_eq!(key.activation_date(), at("2026-01-02T18:15:00Z"));
            assert_eq!(key.expiration_date(), at("2026-04-01T00:00:00Z"));
            assert!(!key.is_revoked());
        }
        assert!(document.contains("<expirationDate>2026-04-01T00:00:00Z</expirationDate>"));
    }

    #[test]
    fn a_key_that_cannot_be_used_says_why_without_its_secret() {
        let (id, document) = document();
        let secret = STANDARD.encode([7; 64]);
        for (from, to, expected) in [
            ("AES_256_CBC", "ROT13", "The algorithm 'ROT13' is not supported."),
            ("HMACSHA256", "MD5", "The algorithm 'MD5' is not supported."),
            ("AuthenticatedEncryptorDescriptorDeserializer", "Mine", "are not supported."),
            ("version=\"1\"", "version=\"2\"", "malformed version."),
            ("2026-04-01T00:00:00Z", "tomorrow", "malformed expirationDate."),
            (secret.as_str(), "AAAA", "The master key is too short."),
            (secret.as_str(), "?", "malformed master key."),
            ("masterKey", "encryptedSecret", "The key is encrypted by '', which is not supported."),
        ] {
            let changed = document.replace(from, to);
            assert_ne!(changed, document);
            let Element::UnusableKey { id: found, error } = read(&changed).unwrap() else { panic!("{from}: usable") };
            assert_eq!(found, id.to_string());
            assert!(error.message().ends_with(expected), "{error}");
        }
        let error = read(&document.replace("</masterKey>", "</masterKex>")).err().unwrap();
        assert!(error.message().contains("isn't well-formed XML") && !error.message().contains(&secret), "{error}");
    }

    #[test]
    fn revocations_can_be_read_back() {
        let now = at("2026-01-02T03:04:05Z");
        for revoked in [Revoked::Key(Guid::new_guid()), Revoked::CreatedBefore(at("2026-01-01T00:00:00.5Z"))] {
            for reason in [None, Some("a < b & \"c\" ]]> \0\u{1}\r\n é")] {
                let document = write_revocation(now, &revoked, reason).unwrap();
                let Element::Revocation(read) = read(&document).unwrap() else { panic!("not a revocation") };
                assert_eq!(read, revoked);
            }
        }
    }

    #[test]
    fn a_revocation_that_cannot_be_read_is_an_error() {
        let document = write_revocation(at("2026-01-02T03:04:05Z"), &Revoked::Key(Guid::new_guid()), None).unwrap();
        for (from, to) in [("id=", "ib="), ("<key", "<kex"), ("version=\"1\"", "version=\"2\"")] {
            assert!(read(&document.replace(from, to)).is_err(), "{from}");
        }
        assert!(matches!(read("<other/>").unwrap(), Element::Unknown(name) if name == "other"));
        assert!(read("").is_err());
    }
}
