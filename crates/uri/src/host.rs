//! Host validation and canonicalization: ports of .NET's
//! `IPv4AddressHelper`, `IPv6AddressHelper`, `DomainNameHelper` and
//! `UncNameHelper`, over the characters of the input.

use crate::escape::is_unreserved;

fn hex_value(c: char) -> u32 {
    c.to_digit(16).unwrap_or(0xFF)
}

fn is_hex(c: char) -> bool {
    c.is_ascii_hexdigit()
}

fn is_digit(c: char) -> bool {
    c.is_ascii_digit()
}

const fn u(c: char) -> char {
    c
}

pub(crate) mod ipv4 {
    use super::*;

    /// `IsValid(name, out end, allowIPv6, notImplicitFile, unknownScheme)`.
    pub(crate) fn is_valid(
        name: &[char],
        allow_ipv6: bool,
        not_implicit_file: bool,
        unknown_scheme: bool,
    ) -> Option<usize> {
        if allow_ipv6 || unknown_scheme {
            is_valid_canonical(name, allow_ipv6, not_implicit_file)
        } else {
            parse_non_canonical(name, not_implicit_file).map(|(_, end)| end)
        }
    }

    /// `IsValidCanonical`: exactly four decimal parts without leading zeros.
    pub(crate) fn is_valid_canonical(name: &[char], allow_ipv6: bool, not_implicit_file: bool) -> Option<usize> {
        let mut dots = 0;
        let mut number: u32 = 0;
        let mut have_number = false;
        let mut start = 0;
        while start < name.len() {
            let ch = name[start];
            if allow_ipv6 {
                if ch == u(']') || ch == u('/') || ch == u('%') {
                    break;
                }
            } else if ch == u('/')
                || ch == u('\\')
                || (not_implicit_file && (ch == u(':') || ch == u('?') || ch == u('#')))
            {
                break;
            }
            if is_digit(ch) {
                let digit = ch as u32 - '0' as u32;
                if !have_number && digit == 0 && name.get(start + 1).is_some_and(|&c| is_digit(c)) {
                    return None;
                }
                have_number = true;
                number = number * 10 + digit;
                if number > 255 {
                    return None;
                }
            } else if ch == u('.') {
                if !have_number {
                    return None;
                }
                dots += 1;
                have_number = false;
                number = 0;
            } else {
                return None;
            }
            start += 1;
        }
        (dots == 3 && have_number).then_some(start)
    }

    /// `ParseNonCanonical`: the address and where it ends. Accepts the
    /// shorthand forms `inet_aton` does (`127.1`, `0x7f.0.0.1`, `017.0.0.1`,
    /// `2130706433`).
    pub(crate) fn parse_non_canonical(name: &[char], not_implicit_file: bool) -> Option<(u32, usize)> {
        const MAX: u64 = u32::MAX as u64;
        let mut parts = [0u64; 3];
        let mut current_value: u64 = 0;
        let mut at_least_one_char = false;
        let mut dot_count = 0;
        let mut current = 0;
        let mut ch = '\0';
        while current < name.len() {
            ch = name[current];
            current_value = 0;
            let mut base = 10;
            if ch == u('0') {
                current += 1;
                at_least_one_char = true;
                if current < name.len() {
                    ch = name[current];
                    if ch == u('x') || ch == u('X') {
                        base = 16;
                        current += 1;
                        at_least_one_char = false;
                    } else {
                        base = 8;
                    }
                }
            }
            while current < name.len() {
                ch = name[current];
                let digit = hex_value(ch);
                if digit >= base {
                    break;
                }
                current_value = current_value * u64::from(base) + u64::from(digit);
                if current_value > MAX {
                    return None;
                }
                at_least_one_char = true;
                current += 1;
            }
            if current < name.len() && ch == u('.') {
                if dot_count >= 3 || !at_least_one_char || current_value > 0xFF {
                    return None;
                }
                parts[dot_count] = current_value;
                dot_count += 1;
                at_least_one_char = false;
                current += 1;
                continue;
            }
            break;
        }
        let end = if !at_least_one_char {
            return None;
        } else if current >= name.len() {
            name.len()
        } else if ch == u('/') || ch == u('\\') || (not_implicit_file && (ch == u(':') || ch == u('?') || ch == u('#')))
        {
            current
        } else {
            return None;
        };
        let value = match dot_count {
            0 => current_value,
            1 if current_value <= 0xFF_FFFF => (parts[0] << 24) | current_value,
            2 if current_value <= 0xFFFF => (parts[0] << 24) | (parts[1] << 16) | current_value,
            3 if current_value <= 0xFF => (parts[0] << 24) | (parts[1] << 16) | (parts[2] << 8) | current_value,
            _ => return None,
        };
        Some((value as u32, end))
    }

    /// `ParseCanonicalName`: dotted decimal, and whether it is a loopback
    /// address (`127.x.x.x`).
    pub(crate) fn parse_canonical_name(name: &[char]) -> (String, bool) {
        let (value, _) = parse_non_canonical(name, true).expect("validated");
        let bytes = value.to_be_bytes();
        let mut out = String::with_capacity(15);
        for (i, &n) in bytes.iter().enumerate() {
            if i > 0 {
                out.push('.');
            }
            if n >= 100 {
                out.push(char::from(b'0' + n / 100));
            }
            if n >= 10 {
                out.push(char::from(b'0' + n / 10 % 10));
            }
            out.push(char::from(b'0' + n % 10));
        }
        (out, bytes[0] == 127)
    }

    /// `ParseHostNumber`: the decimal dotted quad embedded in an IPv6
    /// address.
    pub(crate) fn parse_host_number(s: &[char]) -> u32 {
        let mut numbers = [0u8; 4];
        let mut start = 0;
        for n in &mut numbers {
            let mut b: u32 = 0;
            while start < s.len() && s[start] != u('.') && s[start] != u(':') {
                b = b.wrapping_mul(10).wrapping_add((s[start] as u32).wrapping_sub('0' as u32));
                start += 1;
            }
            *n = b as u8;
            start += 1;
        }
        u32::from_be_bytes(numbers)
    }
}

pub(crate) mod ipv6 {
    use super::*;

    /// `IsValid(name, out length)` for `[...]` hosts in a URI: the length up
    /// to and including `]`.
    pub(crate) fn is_valid(name: &[char]) -> Option<usize> {
        let mut sequence_count = 0;
        let mut sequence_length = 0;
        let mut have_compressor = false;
        let mut have_ipv4 = false;
        let mut expecting_number = true;
        let mut last_sequence = 1;
        if name.len() < 3 || (name[1] == u(':') && name[2] != u(':')) {
            return None;
        }
        let mut i = 1;
        while i < name.len() {
            if is_hex(name[i]) {
                sequence_length += 1;
                expecting_number = false;
            } else {
                if sequence_length > 4 {
                    return None;
                }
                if sequence_length != 0 {
                    sequence_count += 1;
                    last_sequence = i - sequence_length;
                }
                let mut ch = name[i];
                if ch == u('%') {
                    loop {
                        i += 1;
                        if i == name.len() {
                            return None;
                        }
                        if name[i] == u(']') {
                            ch = u(']');
                            break;
                        }
                        let c = name[i];
                        if c != '%' && !is_unreserved(c) {
                            return None;
                        }
                    }
                }
                match ch {
                    ']' => {
                        let ok =
                            !expecting_number && if have_compressor { sequence_count < 8 } else { sequence_count == 8 };
                        return ok.then_some(i + 1);
                    }
                    ':' => {
                        if i > 0 && name[i - 1] == u(':') {
                            if have_compressor {
                                return None;
                            }
                            have_compressor = true;
                            expecting_number = false;
                        } else {
                            expecting_number = true;
                        }
                    }
                    '.' => {
                        if have_ipv4 {
                            return None;
                        }
                        let end = ipv4::is_valid(&name[last_sequence..], true, false, false)?;
                        i = last_sequence + end;
                        sequence_count += 1;
                        have_ipv4 = true;
                        sequence_length = 0;
                        continue;
                    }
                    _ => return None,
                }
                sequence_length = 0;
            }
            i += 1;
        }
        None
    }

    /// `Parse`: the eight 16-bit groups and the `%scope` id, if any.
    pub(crate) fn parse(address: &[char]) -> ([u16; 8], Option<String>) {
        let mut numbers = [0u16; 8];
        let mut number: u32 = 0;
        let mut index = 0;
        let mut compressor_index: isize = -1;
        let mut number_is_valid = true;
        let mut scope_id = None;
        let mut i = usize::from(address.first() == Some(&'['));
        while i < address.len() && address[i] != u(']') {
            let ch = address[i];
            if ch == u('%') {
                if number_is_valid {
                    numbers[index] = number as u16;
                    index += 1;
                    number_is_valid = false;
                }
                let scope_start = i;
                i += 1;
                while i < address.len() && address[i] != u(']') && address[i] != u('/') {
                    i += 1;
                }
                scope_id = Some(address[scope_start..i].iter().collect());
                while i < address.len() && address[i] != u(']') {
                    i += 1;
                }
            } else if ch == u(':') {
                numbers[index] = number as u16;
                index += 1;
                number = 0;
                i += 1;
                if address.get(i) == Some(&u(':')) {
                    compressor_index = index as isize;
                    i += 1;
                } else if compressor_index < 0 && index < 6 {
                    continue;
                }
                let mut j = i;
                while j < address.len()
                    && address[j] != u(']')
                    && address[j] != u(':')
                    && address[j] != u('%')
                    && address[j] != u('/')
                    && j < i + 4
                {
                    if address[j] == u('.') {
                        while j < address.len() && address[j] != u(']') && address[j] != u('/') && address[j] != u('%')
                        {
                            j += 1;
                        }
                        let v4 = ipv4::parse_host_number(&address[i..j]);
                        numbers[index] = (v4 >> 16) as u16;
                        numbers[index + 1] = v4 as u16;
                        index += 2;
                        i = j;
                        number = 0;
                        number_is_valid = false;
                        break;
                    }
                    j += 1;
                }
            } else if ch == u('/') {
                if number_is_valid {
                    numbers[index] = number as u16;
                    index += 1;
                    number_is_valid = false;
                }
                i += 1;
                while i < address.len() && address[i] != u(']') {
                    i += 1;
                }
            } else {
                number = number * 16 + hex_value(ch);
                i += 1;
            }
        }
        if number_is_valid {
            numbers[index] = number as u16;
            index += 1;
        }
        if compressor_index > 0 {
            let compressor_index = compressor_index as usize;
            let mut to = 7;
            let mut from = index as isize - 1;
            if from != to as isize {
                for _ in 0..(index - compressor_index) {
                    numbers[to] = numbers[from as usize];
                    numbers[from as usize] = 0;
                    to -= 1;
                    from -= 1;
                }
            }
        }
        (numbers, scope_id)
    }

    fn compression_range(numbers: &[u16; 8]) -> Option<(usize, usize)> {
        let (mut longest_len, mut longest_start, mut current) = (0, 0, 0);
        for (i, &n) in numbers.iter().enumerate() {
            if n == 0 {
                current += 1;
                if current > longest_len {
                    longest_len = current;
                    longest_start = i + 1 - current;
                }
            } else {
                current = 0;
            }
        }
        (longest_len > 1).then_some((longest_start, longest_start + longest_len))
    }

    fn should_have_ipv4_embedded(n: &[u16; 8]) -> bool {
        if n[..4] == [0; 4]
            && n[6] != 0
            && ((n[4] == 0 && (n[5] == 0 || n[5] == 0xFFFF)) || (n[4] == 0xFFFF && n[5] == 0))
        {
            return true;
        }
        n[4] == 0 && n[5] == 0x5EFE
    }

    fn is_loopback(n: &[u16; 8]) -> bool {
        n[..5].iter().all(|&x| x == 0)
            && ((n[5] == 0 && n[6] == 0 && n[7] == 1) || (n[6] == 0x7F00 && n[7] == 1 && (n[5] == 0 || n[5] == 0xFFFF)))
    }

    /// `ParseCanonicalName`: `[compressed:form]`, whether it is loopback,
    /// and the scope id.
    pub(crate) fn parse_canonical_name(s: &[char]) -> (String, bool, Option<String>) {
        let (numbers, scope) = parse(s);
        let range = compression_range(&numbers);
        let embedded = should_have_ipv4_embedded(&numbers);
        let mut out = String::with_capacity(48);
        out.push('[');
        for i in 0..8 {
            if embedded && i == 6 {
                out.push(':');
                let (a, b) = (numbers[6], numbers[7]);
                out.push_str(&format!("{}.{}.{}.{}", a >> 8, a & 0xFF, b >> 8, b & 0xFF));
                break;
            }
            if let Some((start, end)) = range {
                if start == i {
                    out.push(':');
                }
                if start <= i && end == 8 {
                    out.push(':');
                    break;
                }
                if start <= i && i < end {
                    continue;
                }
            }
            if i != 0 {
                out.push(':');
            }
            out.push_str(&format!("{:x}", numbers[i]));
        }
        out.push(']');
        (out, is_loopback(&numbers), scope)
    }
}

pub(crate) mod dns {
    use super::*;

    const IRI_DOTS: [char; 4] = ['.', '\u{3002}', '\u{FF0E}', '\u{FF61}'];

    fn is_valid_char(c: char) -> bool {
        c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'
    }

    fn is_iri_invalid_char(c: char) -> bool {
        matches!(
            c,
            '\0'..=' '
                | '\u{7F}'..='\u{9F}'
                | '!'
                | '"'
                | '#'..='&'
                | '\''..=','
                | '/'
                | ':'..='@'
                | '['..='^'
                | '`'
                | '{'..='~'
        )
    }

    /// `IsValid(hostname, iri, notImplicitFile, out length)`.
    pub(crate) fn is_valid(hostname: &[char], iri: bool, not_implicit_file: bool) -> Option<usize> {
        let invalid = if iri {
            hostname.iter().position(|&c| is_iri_invalid_char(c))
        } else {
            hostname.iter().position(|&c| !is_valid_char(c))
        };
        let mut host = hostname;
        if let Some(index) = invalid {
            let c = hostname[index];
            if c == u('/') || c == u('\\') || (not_implicit_file && (c == u(':') || c == u('?') || c == u('#'))) {
                host = &hostname[..index];
            } else {
                return None;
            }
        }
        let length = host.len();
        if length == 0 {
            return None;
        }
        loop {
            let first = host[0];
            if (!iri || (first as u32) < 0xA0) && !first.is_ascii_alphanumeric() {
                return None;
            }
            let dot = if iri {
                host.iter().position(|c| IRI_DOTS.contains(c))
            } else {
                host.iter().position(|&c| c == u('.'))
            };
            let mut label_length = dot.unwrap_or(host.len());
            if iri {
                let label = &host[..label_length];
                if !label.iter().all(char::is_ascii) {
                    // Room for the "xn--" prefix and punycode expansion,
                    // counted in UTF-16 units as .NET does.
                    label_length += 4;
                    for &c in label {
                        if c as u32 > 0xFFFF {
                            label_length += 3;
                        } else if c as u32 > 0xFF {
                            label_length += 1;
                        }
                    }
                }
            }
            if !(1..=63).contains(&label_length) {
                return None;
            }
            match dot {
                None => return Some(length),
                Some(d) => {
                    host = &host[d + 1..];
                    if host.is_empty() {
                        return Some(length);
                    }
                }
            }
        }
    }

    /// `ParseCanonicalName`: lower-cased, with `localhost`/`loopback`
    /// becoming `localhost`.
    pub(crate) fn parse_canonical_name(name: &str) -> (String, bool) {
        if name.eq_ignore_ascii_case("localhost") || name.eq_ignore_ascii_case("loopback") {
            return ("localhost".to_owned(), true);
        }
        // .NET lower-cases only ASCII letters here.
        (name.to_ascii_lowercase(), false)
    }
}

pub(crate) mod unc {
    use super::*;

    pub(crate) const MAXIMUM_INTERNET_NAME_LENGTH: usize = 256;

    fn is_letter(c: char) -> bool {
        c.is_alphabetic()
    }

    /// `IsValid(name, notImplicitFile, out nameLength)`.
    pub(crate) fn is_valid(name: &[char], not_implicit_file: bool) -> Option<usize> {
        let delimiter =
            |c: char| c == u('/') || c == u('\\') || (not_implicit_file && (c == u(':') || c == u('?') || c == u('#')));
        let mut valid_short_name = false;
        let mut i = 0;
        while i < name.len() {
            let c = name[i];
            if is_letter(c) || c == u('-') || c == u('_') {
                valid_short_name = true;
            } else if delimiter(c) {
                break;
            } else if c == u('.') {
                i += 1;
                break;
            } else if !is_digit(c) {
                return None;
            }
            i += 1;
        }
        if !valid_short_name {
            return None;
        }
        while i < name.len() {
            let c = name[i];
            if delimiter(c) {
                break;
            } else if c == u('.') {
                if !valid_short_name || name[i - 1] == u('.') {
                    return None;
                }
                valid_short_name = false;
            } else if c == u('-') || c == u('_') {
                if !valid_short_name {
                    return None;
                }
            } else if is_letter(c) || is_digit(c) {
                valid_short_name = true;
            } else {
                return None;
            }
            i += 1;
        }
        if !valid_short_name && (i == 0 || name[i - 1] != u('.')) {
            return None;
        }
        Some(i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn ipv4_forms() {
        let canon = |s: &str| ipv4::parse_canonical_name(&w(s)).0;
        assert_eq!(canon("127.0.0.1"), "127.0.0.1");
        assert_eq!(canon("127.1"), "127.0.0.1");
        assert_eq!(canon("0x7f.1"), "127.0.0.1");
        assert_eq!(canon("017.0.0.1"), "15.0.0.1");
        assert_eq!(canon("2130706433"), "127.0.0.1");
        assert!(ipv4::parse_non_canonical(&w("1.2.3.256"), true).is_none());
        assert!(ipv4::parse_non_canonical(&w("1.2.3."), true).is_none());
        assert_eq!(ipv4::parse_non_canonical(&w("1.2.3.4:80"), true).map(|r| r.1), Some(7));
        assert_eq!(ipv4::is_valid_canonical(&w("1.2.3.4]"), true, false), Some(7));
        assert!(ipv4::is_valid_canonical(&w("01.2.3.4"), false, true).is_none());
    }

    #[test]
    fn ipv6_forms() {
        let canon = |s: &str| ipv6::parse_canonical_name(&w(s));
        assert_eq!(canon("[::1]").0, "[::1]");
        assert!(canon("[::1]").1);
        assert_eq!(canon("[2001:DB8:0:0:0:0:0:1]").0, "[2001:db8::1]");
        assert_eq!(canon("[::ffff:192.168.1.1]").0, "[::ffff:192.168.1.1]");
        assert_eq!(canon("[fe80::1%eth0]").2.as_deref(), Some("%eth0"));
        assert_eq!(canon("[1:0:0:2:0:0:0:3]").0, "[1:0:0:2::3]");
        assert_eq!(canon("[1:2:3:4:5:6:7:0]").0, "[1:2:3:4:5:6:7:0]");
        assert_eq!(canon("[1:2:3:4:5:6:0:0]").0, "[1:2:3:4:5:6::]");
        assert_eq!(ipv6::is_valid(&w("[::1]:80")), Some(5));
        assert_eq!(ipv6::is_valid(&w("[::ffff:1.2.3.4]")), Some(16));
        assert!(ipv6::is_valid(&w("[:1]")).is_none());
        assert!(ipv6::is_valid(&w("[1:2:3:4:5:6:7:8:9]")).is_none());
        assert!(ipv6::is_valid(&w("[1::2::3]")).is_none());
    }

    #[test]
    fn dns_and_unc() {
        assert_eq!(dns::is_valid(&w("example.com/path"), false, true), Some(11));
        assert_eq!(dns::is_valid(&w("example.com:80"), false, true), Some(11));
        assert!(dns::is_valid(&w("-bad.com"), false, true).is_none());
        assert!(dns::is_valid(&w("a b.com"), false, true).is_none());
        assert_eq!(dns::is_valid(&w("bücher.de"), true, true), Some(9));
        assert!(dns::is_valid(&w(&"a".repeat(64)), false, true).is_none());
        assert_eq!(dns::parse_canonical_name("LoopBack"), ("localhost".to_owned(), true));
        assert_eq!(dns::parse_canonical_name("Example.COM").0, "example.com");
        assert_eq!(unc::is_valid(&w("server/share"), true), Some(6));
        assert!(unc::is_valid(&w("123"), true).is_none());
    }
}
