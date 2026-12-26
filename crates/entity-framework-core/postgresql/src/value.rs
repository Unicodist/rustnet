//! How values are sent and read: the binary formats of PostgreSQL's types.

use std::fmt::Write;

use bytes::{BufMut, BytesMut};
use postgres_protocol::{IsNull, Oid};
use rustnet_entity_framework_core::{DbType, DbValue};
use rustnet_system::globalization::NumberStyles;
use rustnet_system::{DateOnly, DateTime, DateTimeKind, DateTimeOffset, Decimal, Exception, Guid, Result};
use rustnet_system::{INumberBase, TimeOnly, TimeSpan};

use crate::query::is_without_time_zone;

/// The object ids of the types, from `pg_type.dat`.
pub(crate) mod oid {
    use postgres_protocol::Oid;

    /// The server finds out the type.
    pub(crate) const UNSPECIFIED: Oid = 0;
    pub(crate) const BOOL: Oid = 16;
    pub(crate) const BYTEA: Oid = 17;
    pub(crate) const INT8: Oid = 20;
    pub(crate) const INT2: Oid = 21;
    pub(crate) const INT4: Oid = 23;
    pub(crate) const TEXT: Oid = 25;
    pub(crate) const OID: Oid = 26;
    pub(crate) const XID: Oid = 28;
    pub(crate) const FLOAT4: Oid = 700;
    pub(crate) const FLOAT8: Oid = 701;
    pub(crate) const MONEY: Oid = 790;
    pub(crate) const BPCHAR: Oid = 1042;
    pub(crate) const VARCHAR: Oid = 1043;
    pub(crate) const DATE: Oid = 1082;
    pub(crate) const TIME: Oid = 1083;
    pub(crate) const TIMESTAMP: Oid = 1114;
    pub(crate) const TIMESTAMPTZ: Oid = 1184;
    pub(crate) const INTERVAL: Oid = 1186;
    pub(crate) const NUMERIC: Oid = 1700;
    pub(crate) const UUID: Oid = 2950;
    pub(crate) const XID8: Oid = 5069;
}

pub(crate) const TEXT_FORMAT: i16 = 0;
pub(crate) const BINARY_FORMAT: i16 = 1;

/// 2000-01-01, where PostgreSQL counts from.
const EPOCH_TICKS: i64 = 630_822_816_000_000_000;
const EPOCH_DAY_NUMBER: i32 = 730_119;
const TICKS_PER_MICROSECOND: i64 = TimeSpan::TICKS_PER_MICROSECOND;

const NUMERIC_NEGATIVE: u16 = 0x4000;
/// Digits of `numeric` have base 10000.
const NUMERIC_BASE: u128 = 10_000;

/// The type that a parameter is sent as. `None` for a `DateTime`, whose type
/// depends on the column.
pub(crate) fn parameter_type(value: &DbValue) -> Option<Oid> {
    Some(match value {
        DbValue::Boolean(_) => oid::BOOL,
        DbValue::SByte(_) | DbValue::Byte(_) | DbValue::Int16(_) => oid::INT2,
        DbValue::UInt16(_) | DbValue::Int32(_) => oid::INT4,
        DbValue::Int64(_) => oid::INT8,
        DbValue::UInt64(_) | DbValue::Decimal(_) => oid::NUMERIC,
        DbValue::Single(_) => oid::FLOAT4,
        DbValue::Double(_) => oid::FLOAT8,
        DbValue::Binary(_) => oid::BYTEA,
        DbValue::Guid(_) => oid::UUID,
        DbValue::DateTime(_) => return None,
        DbValue::DateTimeOffset(_) => oid::TIMESTAMPTZ,
        DbValue::Date(_) => oid::DATE,
        DbValue::Time(_) => oid::TIME,
        DbValue::TimeSpan(_) => oid::INTERVAL,
        // Text can become any type, such as an enum, `jsonb` or `citext`. A
        // `u32` can be a `bigint` or an `xid`.
        _ => oid::UNSPECIFIED,
    })
}

/// The type for a `DateTime` when the server's answer is neither of the two:
/// what Npgsql infers.
pub(crate) fn date_time_type(value: &DbValue) -> Oid {
    match value {
        DbValue::DateTime(v) if v.kind() == DateTimeKind::Utc => oid::TIMESTAMPTZ,
        _ => oid::TIMESTAMP,
    }
}

/// Whether a `DateTime` has the kind for a type. The limits have none, because
/// they become infinity.
pub(crate) fn can_be_written_as(value: &DbValue, target: Oid) -> bool {
    match value {
        DbValue::DateTime(v) if v.ticks() == 0 || v.ticks() == DateTime::MAX_VALUE.ticks() => true,
        DbValue::DateTime(v) => (v.kind() == DateTimeKind::Utc) == (target == oid::TIMESTAMPTZ),
        _ => true,
    }
}

fn check_kind(value: &DbValue, target: Oid) -> Result<()> {
    let DbValue::DateTime(v) = value else { return Ok(()) };
    if can_be_written_as(value, target) {
        return Ok(());
    }
    let message = if target == oid::TIMESTAMPTZ {
        format!(
            "Cannot write DateTime with Kind={:?} to PostgreSQL type 'timestamp with time zone', only UTC is supported.",
            v.kind()
        )
    } else {
        "Cannot write DateTime with Kind=UTC to PostgreSQL type 'timestamp without time zone', consider using \
         'timestamp with time zone'."
            .to_owned()
    };
    Err(Exception::argument("value", message))
}

/// Whether a value that is written as SQL has the kind for the type of its
/// column.
pub(crate) fn check_time(column_type: &str, value: &DbValue) -> Result<()> {
    if !column_type.trim_start().to_ascii_lowercase().starts_with("timestamp") {
        return Ok(());
    }
    check_kind(value, if is_without_time_zone(column_type) { oid::TIMESTAMP } else { oid::TIMESTAMPTZ })
}

pub(crate) fn parameter_format(value: &DbValue) -> i16 {
    if parameter_type(value) == Some(oid::UNSPECIFIED) { TEXT_FORMAT } else { BINARY_FORMAT }
}

fn put_numeric(buffer: &mut BytesMut, mantissa: u128, scale: u32, is_negative: bool) {
    // The digits are aligned to the decimal point.
    let mut rest = mantissa * 10u128.pow((4 - scale % 4) % 4);
    let fraction = scale.div_ceil(4);
    let mut digits = [0u16; 12];
    let (mut count, mut skipped) = (0, 0);
    while rest > 0 {
        let digit = (rest % NUMERIC_BASE) as u16;
        rest /= NUMERIC_BASE;
        if count == 0 && digit == 0 {
            skipped += 1; // zeros at the end aren't sent
        } else {
            digits[count] = digit;
            count += 1;
        }
    }
    let weight = if count == 0 { 0 } else { (count + skipped) as i16 - fraction as i16 - 1 };
    buffer.put_u16(count as u16);
    buffer.put_i16(weight);
    buffer.put_u16(if is_negative && count > 0 { NUMERIC_NEGATIVE } else { 0 });
    buffer.put_u16(scale as u16);
    for digit in digits[..count].iter().rev() {
        buffer.put_u16(*digit);
    }
}

fn mantissa(value: Decimal) -> u128 {
    let [lo, mid, hi, _] = value.get_bits().map(|part| u128::from(part as u32));
    hi << 64 | mid << 32 | lo
}

/// Microseconds since 2000. The fraction of a microsecond is lost.
fn put_timestamp(buffer: &mut BytesMut, ticks: i64) {
    buffer.put_i64(match ticks {
        0 => i64::MIN, // -infinity
        ticks if ticks == DateTime::MAX_VALUE.ticks() => i64::MAX,
        // Down, also before 2000.
        ticks => (ticks - EPOCH_TICKS).div_euclid(TICKS_PER_MICROSECOND),
    });
}

/// Writes a parameter in the format of [`parameter_format`]. `target` is the
/// type that the statement was prepared with.
pub(crate) fn write(value: &DbValue, target: Oid, buffer: &mut BytesMut) -> Result<IsNull> {
    match value {
        DbValue::Null => return Ok(IsNull::Yes),
        DbValue::Boolean(v) => buffer.put_u8((*v).into()),
        DbValue::SByte(v) => buffer.put_i16((*v).into()),
        DbValue::Byte(v) => buffer.put_i16((*v).into()),
        DbValue::Int16(v) => buffer.put_i16(*v),
        DbValue::UInt16(v) => buffer.put_i32((*v).into()),
        DbValue::Int32(v) => buffer.put_i32(*v),
        DbValue::UInt32(v) => {
            let _ = write!(buffer, "{v}");
        }
        DbValue::Int64(v) => buffer.put_i64(*v),
        DbValue::UInt64(v) => put_numeric(buffer, (*v).into(), 0, false),
        DbValue::Single(v) => buffer.put_f32(*v),
        DbValue::Double(v) => buffer.put_f64(*v),
        DbValue::Decimal(v) => put_numeric(buffer, mantissa(*v), v.scale().into(), v.is_negative()),
        DbValue::String(v) => buffer.put_slice(v.as_bytes()),
        DbValue::Binary(v) => buffer.put_slice(v),
        DbValue::Guid(v) => buffer.put_slice(&v.to_be_bytes()),
        DbValue::DateTime(v) => {
            check_kind(value, target)?;
            put_timestamp(buffer, v.ticks());
        }
        DbValue::DateTimeOffset(v) => {
            check_offset(v)?;
            put_timestamp(buffer, v.utc_ticks());
        }
        DbValue::Date(v) => buffer.put_i32(match *v {
            DateOnly::MIN_VALUE => i32::MIN,
            DateOnly::MAX_VALUE => i32::MAX,
            v => v.day_number() - EPOCH_DAY_NUMBER,
        }),
        DbValue::Time(v) => buffer.put_i64(v.ticks() / TICKS_PER_MICROSECOND),
        DbValue::TimeSpan(v) => {
            buffer.put_i64(v.ticks() % TimeSpan::TICKS_PER_DAY / TICKS_PER_MICROSECOND);
            buffer.put_i32((v.ticks() / TimeSpan::TICKS_PER_DAY) as i32);
            buffer.put_i32(0); // months
        }
        _ => {
            return Err(Exception::not_supported(format!("The PostgreSQL provider can't write the value '{value}'.")));
        }
    }
    Ok(IsNull::No)
}

fn check_offset(value: &DateTimeOffset) -> Result<()> {
    if value.offset() == TimeSpan::ZERO {
        return Ok(());
    }
    Err(Exception::argument(
        "value",
        format!(
            "Cannot write DateTimeOffset with Offset={} to PostgreSQL type 'timestamp with time zone', only offset 0 \
             (UTC) is supported. ",
            value.offset()
        ),
    ))
}

/// Reads an integer of the binary formats that have one.
fn read_integer(oid: Oid, bytes: &[u8]) -> Option<i128> {
    Some(match (oid, bytes.len()) {
        (oid::INT2, _) => i16::from_be_bytes(bytes.try_into().ok()?).into(),
        (oid::INT4, _) => i32::from_be_bytes(bytes.try_into().ok()?).into(),
        (oid::INT8, _) => i64::from_be_bytes(bytes.try_into().ok()?).into(),
        (oid::XID | oid::OID, _) => u32::from_be_bytes(bytes.try_into().ok()?).into(),
        (oid::XID8, _) => u64::from_be_bytes(bytes.try_into().ok()?).into(),
        _ => return None,
    })
}

struct Numeric {
    weight: i32,
    is_negative: bool,
    scale: u32,
    digits: Vec<u16>,
}

impl Numeric {
    /// `None` for `NaN` and infinity.
    fn read(bytes: &[u8]) -> Option<Self> {
        let mut parts = bytes.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]]));
        let (count, weight, sign, scale) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        let digits: Vec<_> = parts.collect();
        if digits.len() != usize::from(count) || !matches!(sign, 0 | NUMERIC_NEGATIVE) {
            return None;
        }
        Some(Self { weight: (weight as i16).into(), is_negative: sign != 0, scale: scale.into(), digits })
    }

    /// `None` if it is too large.
    fn to_decimal(&self) -> Option<Decimal> {
        self.to_decimal_exactly().or_else(|| {
            // More digits than a `Decimal` has are rounded.
            Decimal::try_parse_styles(&self.to_text(), NumberStyles::FLOAT).ok()?
        })
    }

    fn to_decimal_exactly(&self) -> Option<Decimal> {
        let mut mantissa = 0u128;
        for digit in &self.digits {
            mantissa = mantissa.checked_mul(NUMERIC_BASE)?.checked_add((*digit).into())?;
        }
        // How far the last digit is behind the decimal point.
        let position = (self.digits.len() as i32 - 1 - self.weight) * 4;
        let shift = self.scale as i32 - position;
        if mantissa != 0 && shift >= 0 {
            mantissa = mantissa.checked_mul(10u128.checked_pow(shift as u32)?)?;
        } else if mantissa != 0 {
            // The digits beyond the scale are zeros.
            mantissa /= 10u128.checked_pow(-shift as u32)?;
        }
        let scale = u8::try_from(self.scale).ok().filter(|scale| *scale <= 28)?;
        let part = |shift: u32| (mantissa >> shift) as u32;
        if mantissa >> 96 != 0 {
            return None;
        }
        Decimal::from_parts(part(0), part(32), part(64), self.is_negative, scale).ok()
    }

    fn to_text(&self) -> String {
        let digit = |index: i32| usize::try_from(index).ok().and_then(|i| self.digits.get(i)).copied().unwrap_or(0);
        let mut text = String::new();
        if self.is_negative {
            text.push('-');
        }
        text.push('0');
        for index in 0..=self.weight {
            let _ = write!(text, "{:04}", digit(index));
        }
        if self.scale > 0 {
            text.push('.');
            let start = text.len();
            for index in 0..self.scale.div_ceil(4) as i32 {
                let _ = write!(text, "{:04}", digit(self.weight + 1 + index));
            }
            text.truncate(start + self.scale as usize);
        }
        text
    }
}

/// The ticks of a `timestamp`, or `None` if .NET has no such date.
fn read_timestamp(bytes: &[u8]) -> Option<i64> {
    Some(match i64::from_be_bytes(bytes.try_into().ok()?) {
        i64::MIN => 0,
        i64::MAX => DateTime::MAX_VALUE.ticks(),
        value => value
            .checked_mul(TICKS_PER_MICROSECOND)?
            .checked_add(EPOCH_TICKS)
            .filter(|ticks| (0..=DateTime::MAX_VALUE.ticks()).contains(ticks))?,
    })
}

fn read_date(bytes: &[u8]) -> Option<DateOnly> {
    match i32::from_be_bytes(bytes.try_into().ok()?) {
        i32::MIN => Some(DateOnly::MIN_VALUE),
        i32::MAX => Some(DateOnly::MAX_VALUE),
        days => DateOnly::from_day_number(days.checked_add(EPOCH_DAY_NUMBER)?).ok(),
    }
}

/// `None` for months, which have no fixed length.
fn read_interval(bytes: &[u8]) -> Option<TimeSpan> {
    let bytes: &[u8; 16] = bytes.try_into().ok()?;
    let microseconds = i64::from_be_bytes(bytes[..8].try_into().ok()?);
    let days = i32::from_be_bytes(bytes[8..12].try_into().ok()?);
    if bytes[12..] != [0; 4] {
        return None;
    }
    let ticks = microseconds.checked_mul(TICKS_PER_MICROSECOND)?;
    Some(TimeSpan::from_ticks(i64::from(days).checked_mul(TimeSpan::TICKS_PER_DAY)?.checked_add(ticks)?))
}

/// The value as the type that the server says it has, or `None` if it has no
/// counterpart.
fn read_natural(oid: Oid, bytes: &[u8]) -> Option<DbValue> {
    Some(match oid {
        oid::BOOL => DbValue::Boolean(*bytes.first()? != 0),
        oid::FLOAT4 => DbValue::Single(f32::from_be_bytes(bytes.try_into().ok()?)),
        oid::FLOAT8 => DbValue::Double(f64::from_be_bytes(bytes.try_into().ok()?)),
        oid::NUMERIC => DbValue::Decimal(Numeric::read(bytes)?.to_decimal()?),
        // In cents, whatever the locale of the server is.
        oid::MONEY => {
            let cents = i64::from_be_bytes(bytes.try_into().ok()?);
            let part = cents.unsigned_abs();
            DbValue::Decimal(Decimal::from_parts(part as u32, (part >> 32) as u32, 0, cents < 0, 2).ok()?)
        }
        oid::UUID => DbValue::Guid(Guid::from_be_bytes(bytes.try_into().ok()?)),
        oid::DATE => DbValue::Date(read_date(bytes)?),
        oid::TIME => {
            let ticks = i64::from_be_bytes(bytes.try_into().ok()?).checked_mul(TICKS_PER_MICROSECOND)?;
            DbValue::Time(TimeOnly::from_ticks(ticks).ok()?)
        }
        oid::TIMESTAMP => {
            DbValue::DateTime(DateTime::from_ticks(read_timestamp(bytes)?, DateTimeKind::Unspecified).ok()?)
        }
        oid::TIMESTAMPTZ => DbValue::DateTime(DateTime::from_ticks(read_timestamp(bytes)?, DateTimeKind::Utc).ok()?),
        oid::INTERVAL => DbValue::TimeSpan(read_interval(bytes)?),
        oid::TEXT | oid::VARCHAR | oid::BPCHAR => DbValue::String(std::str::from_utf8(bytes).ok()?.to_owned()),
        oid => match read_integer(oid, bytes)? {
            value if oid == oid::XID8 => DbValue::UInt64(value.try_into().ok()?),
            value => DbValue::from_integer(value, DbType::Int64)?,
        },
    })
}

fn to_double(value: &Decimal) -> f64 {
    Decimal::to_double(*value)
}

/// Converts a value, or returns it as it is if that isn't possible without
/// loss: the core's error then names the property.
fn convert(value: DbValue, db_type: DbType) -> DbValue {
    let converted = match (&value, db_type) {
        (DbValue::Decimal(v), db_type) if db_type.is_integer() => {
            let integer = v.is_integer().then(|| i128::from(*v));
            integer.and_then(|v| DbValue::from_integer(v, db_type))
        }
        (DbValue::Decimal(v), DbType::Double) => Some(DbValue::Double(to_double(v))),
        (DbValue::Decimal(v), DbType::Single) => Some(DbValue::Single(Decimal::to_single(*v))),
        (DbValue::Single(v), DbType::Double) => Some(DbValue::Double((*v).into())),
        (DbValue::Double(v), DbType::Single) => Some(DbValue::Single(*v as f32)),
        (DbValue::DateTime(v), DbType::DateTimeOffset) if v.kind() == DateTimeKind::Utc => {
            DateTimeOffset::from_ticks(v.ticks(), TimeSpan::ZERO).ok().map(DbValue::DateTimeOffset)
        }
        (DbValue::Date(v), DbType::DateTime) => {
            Some(DbValue::DateTime(v.to_date_time_kind(TimeOnly::MIN_VALUE, DateTimeKind::Unspecified)))
        }
        (value, db_type) => value.as_integer().and_then(|v| match db_type {
            DbType::Decimal => i64::try_from(v).ok().map(|v| DbValue::Decimal(Decimal::new(v))),
            DbType::Double => Some(DbValue::Double(v as f64)),
            DbType::Single => Some(DbValue::Single(v as f32)),
            db_type => DbValue::from_integer(v, db_type),
        }),
    };
    converted.unwrap_or(value)
}

/// The format to ask for a column that is read as `db_type`.
pub(crate) fn result_format(db_type: DbType) -> i16 {
    // Text works for every type, such as an enum.
    if db_type == DbType::String { TEXT_FORMAT } else { BINARY_FORMAT }
}

/// Reads a value that was sent in the format of [`result_format`].
pub(crate) fn read(oid: Oid, bytes: &[u8], db_type: DbType) -> DbValue {
    let raw = || DbValue::Binary(bytes.to_vec());
    if db_type == DbType::String {
        return std::str::from_utf8(bytes).map_or_else(|_| raw(), |text| DbValue::String(text.to_owned()));
    }
    if let Some(value) = read_integer(oid, bytes).and_then(|v| DbValue::from_integer(v, db_type)) {
        return value; // the most frequent case
    }
    if oid == oid::BYTEA {
        return raw();
    }
    // `NaN`, infinity and numbers that are too large for a `Decimal`.
    if oid == oid::NUMERIC && matches!(db_type, DbType::Double | DbType::Single) {
        let value = match Numeric::read(bytes) {
            Some(numeric) => numeric.to_text().parse::<f64>().ok(),
            None => match bytes.get(4..6) {
                Some([0xD0, _]) => Some(f64::INFINITY),
                Some([0xF0, _]) => Some(f64::NEG_INFINITY),
                _ => Some(f64::NAN),
            },
        };
        return value.map_or_else(raw, |value| convert(DbValue::Double(value), db_type));
    }
    match read_natural(oid, bytes) {
        Some(value) => convert(value, db_type),
        None => raw(),
    }
}

/// Appends `'text'`. A backslash has a meaning only with `E`, whatever
/// `standard_conforming_strings` is.
fn append_quoted(sql: &mut String, text: &str) {
    if text.contains('\\') {
        sql.push_str(" E");
    }
    sql.push('\'');
    sql.push_str(&text.replace('\\', "\\\\").replace('\'', "''"));
    sql.push('\'');
}

/// The value as PostgreSQL reads it from text.
fn to_text(value: &DbValue) -> Result<String> {
    let timestamp = |ticks: i64, zone: &str| match ticks {
        0 => "-infinity".to_owned(),
        ticks if ticks == DateTime::MAX_VALUE.ticks() => "infinity".to_owned(),
        ticks => {
            let value = DateTime::from_ticks(ticks, DateTimeKind::Unspecified);
            let text = value.and_then(|v| v.to_string_format("yyyy'-'MM'-'dd' 'HH':'mm':'ss'.'ffffff"));
            text.unwrap_or_default() + zone
        }
    };
    let float = |value: f64, text: String| match value {
        value if value.is_nan() => "NaN".to_owned(),
        value if value.is_infinite() => if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned(),
        _ => text,
    };
    Ok(match value {
        DbValue::Boolean(v) => if *v { "t" } else { "f" }.to_owned(),
        DbValue::Single(v) => float((*v).into(), format!("{v:e}")),
        DbValue::Double(v) => float(*v, format!("{v:e}")),
        DbValue::Decimal(v) => v.to_string(),
        DbValue::String(v) => v.clone(),
        DbValue::Binary(v) => v.iter().fold("\\x".to_owned(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        }),
        DbValue::Guid(v) => v.to_string(),
        DbValue::DateTime(v) => timestamp(v.ticks(), if v.kind() == DateTimeKind::Utc { "+00" } else { "" }),
        DbValue::DateTimeOffset(v) => {
            check_offset(v)?;
            timestamp(v.utc_ticks(), "+00")
        }
        DbValue::Date(DateOnly::MIN_VALUE) => "-infinity".to_owned(),
        DbValue::Date(DateOnly::MAX_VALUE) => "infinity".to_owned(),
        DbValue::Date(v) => v.to_string_format("yyyy'-'MM'-'dd")?,
        DbValue::Time(v) => v.to_string_format("HH':'mm':'ss'.'ffffff")?,
        DbValue::TimeSpan(v) => {
            let (days, rest) = (v.ticks() / TimeSpan::TICKS_PER_DAY, v.ticks() % TimeSpan::TICKS_PER_DAY);
            let (microseconds, sign) = (rest.abs() / TICKS_PER_MICROSECOND, if rest < 0 { "-" } else { "" });
            // Before PostgreSQL 15, no number can be larger than an `i32`.
            format!("{days} days {sign}{}.{:06} seconds", microseconds / 1_000_000, microseconds % 1_000_000)
        }
        value => match value.as_integer() {
            Some(value) => value.to_string(),
            None => {
                return Err(Exception::not_supported(format!(
                    "The PostgreSQL provider can't write the value '{value}'."
                )));
            }
        },
    })
}

/// Writes a value as part of the SQL.
pub(crate) fn append_literal(sql: &mut String, value: &DbValue) -> Result<()> {
    let type_name = match value {
        DbValue::Null => {
            sql.push_str("NULL");
            return Ok(());
        }
        // Without a type, like a parameter.
        DbValue::String(_) => None,
        DbValue::Boolean(_) => Some("boolean"),
        DbValue::Single(_) => Some("real"),
        DbValue::Double(_) => Some("double precision"),
        DbValue::Binary(_) => Some("bytea"),
        DbValue::Guid(_) => Some("uuid"),
        DbValue::DateTime(v) if v.kind() != DateTimeKind::Utc => Some("timestamp without time zone"),
        DbValue::DateTime(_) | DbValue::DateTimeOffset(_) => Some("timestamp with time zone"),
        DbValue::Date(_) => Some("date"),
        DbValue::Time(_) => Some("time without time zone"),
        DbValue::TimeSpan(_) => Some("interval"),
        _ => {
            // A number.
            sql.push_str(&to_text(value)?);
            return Ok(());
        }
    };
    let text = to_text(value)?;
    match type_name {
        Some(type_name) => {
            sql.push_str("CAST(");
            append_quoted(sql, &text);
            let _ = write!(sql, " AS {type_name})");
        }
        None => append_quoted(sql, &text),
    }
    Ok(())
}

/// The text of an array, or `None` if a value has no text that means the same
/// for every type of the column.
pub(crate) fn array_text(values: &[DbValue]) -> Option<String> {
    let mut text = String::from("{");
    for (index, value) in values.iter().enumerate() {
        // The driver has to look at the kind of a `DateTime`.
        if matches!(value, DbValue::DateTime(_) | DbValue::Null) {
            return None;
        }
        if index > 0 {
            text.push(',');
        }
        let element = to_text(value).ok()?;
        if value.as_integer().is_some() {
            text.push_str(&element);
        } else {
            text.push('"');
            for c in element.chars() {
                if matches!(c, '"' | '\\') {
                    text.push('\\');
                }
                text.push(c);
            }
            text.push('"');
        }
    }
    text.push('}');
    Some(text)
}

#[cfg(test)]
mod tests {
    use rustnet_system::decimal;

    use super::*;

    fn numeric(value: Decimal) -> Vec<u16> {
        let mut buffer = BytesMut::new();
        write(&DbValue::Decimal(value), oid::NUMERIC, &mut buffer).unwrap();
        buffer.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect()
    }

    fn bytes(parts: &[u16]) -> Vec<u8> {
        parts.iter().flat_map(|part| part.to_be_bytes()).collect()
    }

    /// As `numeric_send` of the server writes them.
    #[test]
    fn numeric_format() {
        // The number of digits, the weight, the sign, the scale, the digits.
        assert_eq!(numeric(decimal!(0.00)), [0, 0, 0, 2]);
        assert_eq!(numeric(decimal!(-12345.678)), [3, 1, 0x4000, 3, 1, 2345, 6780]);
        assert_eq!(numeric(decimal!(100000000)), [1, 2, 0, 0, 1]);
        assert_eq!(numeric(decimal!(0.00001)), [1, 0xFFFE, 0, 5, 1000]);
        for value in [Decimal::MAX_VALUE, Decimal::MIN_VALUE, decimal!(0.0000000000000000000000000001), decimal!(1.10)]
        {
            let read = read(oid::NUMERIC, &bytes(&numeric(value)), DbType::Decimal);
            assert_eq!(read.to_string(), DbValue::Decimal(value).to_string());
        }
    }

    #[test]
    fn numbers_that_a_decimal_can_not_have() {
        let read = |parts: &[u16], db_type| read(oid::NUMERIC, &bytes(parts), db_type);
        let nan = [0, 0, 0xC000, 0];
        assert!(matches!(read(&nan, DbType::Decimal), DbValue::Binary(_)));
        assert!(matches!(read(&nan, DbType::Double), DbValue::Double(v) if v.is_nan()));
        assert_eq!(read(&[0, 0, 0xF000, 0], DbType::Double), DbValue::Double(f64::NEG_INFINITY));
        // 10^40 and 10^-40
        assert!(matches!(read(&[1, 10, 0, 0, 1], DbType::Decimal), DbValue::Binary(_)));
        assert_eq!(read(&[1, 10, 0, 0, 1], DbType::Double), DbValue::Double(1e40));
        assert!(matches!(read(&[1, 0xFFF6, 0, 40, 1], DbType::Decimal), DbValue::Decimal(v) if v == Decimal::ZERO));
        // Damaged.
        for parts in [&[][..], &[1], &[2, 0, 0, 0, 1], &[0, 0, 1, 0], &[1, 0x7FFF, 0, 0, 1], &[1, 0x8000, 0, 0x7FFF, 1]]
        {
            let _ = read(parts, DbType::Decimal);
            let _ = read(parts, DbType::Double);
        }
        assert!(matches!(super::read(oid::NUMERIC, &[1], DbType::Decimal), DbValue::Binary(_)));
    }

    #[test]
    fn intervals_as_text() {
        for (ticks, expected) in [
            (0, "CAST('0 days 0.000000 seconds' AS interval)"),
            (-10, "CAST('0 days -0.000001 seconds' AS interval)"),
            (-(864_000_000_000 + 73_840_000_000), "CAST('-1 days -7384.000000 seconds' AS interval)"),
            (2 * 864_000_000_000 + 15_000_000, "CAST('2 days 1.500000 seconds' AS interval)"),
        ] {
            let mut sql = String::new();
            append_literal(&mut sql, &DbValue::TimeSpan(TimeSpan::from_ticks(ticks))).unwrap();
            assert_eq!(sql, expected);
        }
    }

    /// Whatever arrives, reading it doesn't panic.
    #[test]
    fn values_of_any_length() {
        use DbType::*;
        let types = [Boolean, Int32, UInt64, Double, Decimal, String, Binary, Guid, DateTime, Date, Time, TimeSpan];
        for oid in [16, 17, 20, 21, 23, 25, 26, 28, 700, 701, 790, 1042, 1082, 1083, 1114, 1184, 1186, 1700, 2950, 5069]
        {
            for length in 0..20 {
                for byte in [0, 0x7F, 0xFF] {
                    let _ = types.map(|db_type| read(oid, &vec![byte; length], db_type));
                }
            }
        }
    }

    #[test]
    fn literals_and_arrays() {
        let literal = |value: DbValue| {
            let mut sql = String::new();
            append_literal(&mut sql, &value).unwrap();
            sql
        };
        assert_eq!(literal(DbValue::String("it's".into())), "'it''s'");
        assert_eq!(literal(DbValue::String("\\'".into())), " E'\\\\'''");
        assert_eq!(literal(DbValue::Binary(vec![1, 255])), r"CAST( E'\\x01ff' AS bytea)");
        assert_eq!(literal(DbValue::Decimal(decimal!(-1.50))), "-1.50");
        assert_eq!(literal(DbValue::Double(f64::NAN)), "CAST('NaN' AS double precision)");
        let texts = ["a\"b", "c\\", "", "NULL", "{,}"].map(|t| DbValue::String(t.into()));
        assert_eq!(array_text(&texts).unwrap(), r#"{"a\"b","c\\","","NULL","{,}"}"#);
        assert_eq!(array_text(&[DbValue::Int32(-1), DbValue::Int32(2)]).unwrap(), "{-1,2}");
        assert_eq!(array_text(&[DbValue::Null]), None);
    }
}
