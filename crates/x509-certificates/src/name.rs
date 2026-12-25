//! `X500DistinguishedName`.

use std::fmt::Write;
use x509_parser::asn1_rs::BmpString;
use x509_parser::x509::{AttributeTypeAndValue, X509Name};

/// `X500DistinguishedName.Name`: such as `CN=example.com, O=Example`, most
/// specific part first.
pub(crate) fn format(name: &X509Name<'_>) -> String {
    let mut text = String::new();
    let parts: Vec<_> = name.iter_rdn().collect();
    for part in parts.into_iter().rev() {
        for (i, attribute) in part.iter().enumerate() {
            if !text.is_empty() {
                text.push_str(if i == 0 { ", " } else { " + " });
            }
            write_attribute(&mut text, attribute);
        }
    }
    text
}

fn write_attribute(text: &mut String, attribute: &AttributeTypeAndValue<'_>) {
    let oid = attribute.attr_type().to_id_string();
    match short_name(&oid) {
        Some(name) => text.push_str(name),
        None => {
            let _ = write!(text, "OID.{oid}");
        }
    }
    text.push('=');
    let value = match attribute.as_str() {
        Ok(value) => value.to_owned(),
        // Such as a BMPString.
        Err(_) => match BmpString::try_from(attribute.attr_value().clone()) {
            Ok(value) => value.string(),
            Err(_) => attribute.as_slice().iter().fold("#".to_owned(), |mut hex, byte| {
                let _ = write!(hex, "{byte:02X}");
                hex
            }),
        },
    };
    let quoted = value.is_empty()
        || value.starts_with(char::is_whitespace)
        || value.ends_with(char::is_whitespace)
        || value.contains([',', '+', '=', '"', '\n', '<', '>', '#', ';']);
    if quoted {
        let _ = write!(text, "\"{}\"", value.replace('"', "\"\""));
    } else {
        text.push_str(&value);
    }
}

fn short_name(oid: &str) -> Option<&'static str> {
    Some(match oid {
        "2.5.4.3" => "CN",
        "2.5.4.4" => "SN",
        "2.5.4.5" => "SERIALNUMBER",
        "2.5.4.6" => "C",
        "2.5.4.7" => "L",
        "2.5.4.8" => "S",
        "2.5.4.9" => "STREET",
        "2.5.4.10" => "O",
        "2.5.4.11" => "OU",
        "2.5.4.12" => "T",
        "2.5.4.42" => "G",
        "2.5.4.43" => "I",
        "1.2.840.113549.1.9.1" => "E",
        "0.9.2342.19200300.100.1.25" => "DC",
        _ => return None,
    })
}
