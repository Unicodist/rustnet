//! `SqliteValueBinder` and `SqliteValueReader`: SQLite has integers, reals,
//! texts and blobs, so the other types are stored as one of them.

use rusqlite::ToSql;
use rusqlite::types::{ToSqlOutput, Value, ValueRef};
use rustnet_entity_framework_core::{DbType, DbValue};
use rustnet_system::globalization::{DateTimeStyles, NumberStyles};
use rustnet_system::{
    DateOnly, DateTime, DateTimeKind, DateTimeOffset, Decimal, Exception, Guid, IFormattable, INumberBase, Result,
    TimeOnly, TimeSpan,
};

const DATE_TIME: &str = r"yyyy\-MM\-dd HH\:mm\:ss.FFFFFFF";
const DATE_TIME_OFFSET: &str = r"yyyy\-MM\-dd HH\:mm\:ss.FFFFFFFzzz";
const DATE: &str = r"yyyy\-MM\-dd";
/// Without the zeros at the end, so that equal numbers are equal texts.
const DECIMAL: &str = "0.0###########################";
const TICKS_PER_SECOND: i64 = 10_000_000;

/// A parameter, converted.
pub(crate) struct Parameter<'a>(ToSqlOutput<'a>);

impl ToSql for Parameter<'_> {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.0.clone())
    }
}

/// The value as SQLite stores it.
pub(crate) fn to_parameter(value: &DbValue) -> Result<Parameter<'_>> {
    let integer = |v: i64| ToSqlOutput::Owned(Value::Integer(v));
    let real = |v: f64| match v.is_nan() {
        // SQLite would store null.
        true => Err(Exception::invalid_operation("Cannot store 'NaN' values.")),
        false => Ok(ToSqlOutput::Owned(Value::Real(v))),
    };
    let text = |v: String| ToSqlOutput::Owned(Value::Text(v));
    Ok(Parameter(match value {
        DbValue::Null => ToSqlOutput::Owned(Value::Null),
        DbValue::Boolean(v) => integer((*v).into()),
        // Numbers above `i64::MAX` are stored as negative ones, like in .NET.
        DbValue::UInt64(v) => integer(*v as i64),
        DbValue::Single(v) => real(f64::from(*v))?,
        DbValue::Double(v) => real(*v)?,
        DbValue::Decimal(v) => text(v.to_string_format(DECIMAL)?),
        DbValue::String(v) => ToSqlOutput::Borrowed(ValueRef::Text(v.as_bytes())),
        DbValue::Binary(v) => ToSqlOutput::Borrowed(ValueRef::Blob(v)),
        DbValue::Guid(v) => text(v.to_string().to_uppercase()),
        DbValue::DateTime(v) => text(v.to_string_format(DATE_TIME)?),
        DbValue::DateTimeOffset(v) => text(v.to_string_format(DATE_TIME_OFFSET)?),
        DbValue::Date(v) => text(v.to_string_format(DATE)?),
        DbValue::Time(v) if v.ticks() % TICKS_PER_SECOND == 0 => text(v.to_string_format(r"HH\:mm\:ss")?),
        DbValue::Time(v) => text(v.to_string_format(r"HH\:mm\:ss\.fffffff")?),
        DbValue::TimeSpan(v) => text(v.to_string()),
        _ => match value.as_integer().and_then(|v| i64::try_from(v).ok()) {
            Some(v) => integer(v),
            None => return Err(Exception::not_supported(format!("SQLite can't store the value {value:?}."))),
        },
    }))
}

/// The value as SQL.
pub(crate) fn append_literal(sql: &mut String, value: &DbValue) -> Result<()> {
    let parameter = to_parameter(value)?.0;
    let value = match &parameter {
        ToSqlOutput::Borrowed(value) => *value,
        ToSqlOutput::Owned(value) => value.into(),
        _ => ValueRef::Null,
    };
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02X}")).collect::<String>();
    match value {
        ValueRef::Null => sql.push_str("NULL"),
        // The number without its sign would be too large.
        ValueRef::Integer(i64::MIN) => sql.push_str("(-9223372036854775807 - 1)"),
        ValueRef::Integer(v) => sql.push_str(&v.to_string()),
        ValueRef::Real(v) if v.is_infinite() => sql.push_str(if v > 0.0 { "9e999" } else { "-9e999" }),
        ValueRef::Real(v) => sql.push_str(&format!("{v:?}")),
        // SQL ends at a null character.
        ValueRef::Text(v) if v.contains(&0) => sql.push_str(&format!("(CAST(X'{}' AS TEXT))", hex(v))),
        ValueRef::Text(v) => {
            sql.push('\'');
            sql.push_str(&String::from_utf8_lossy(v).replace('\'', "''"));
            sql.push('\'');
        }
        ValueRef::Blob(v) => sql.push_str(&format!("X'{}'", hex(v))),
    }
    Ok(())
}

/// Reads a stored value as `db_type`. One that can't be converted is returned
/// as it is stored; the context then reports it with the name of the property.
pub(crate) fn read(value: ValueRef<'_>, db_type: DbType) -> DbValue {
    match value {
        ValueRef::Null => DbValue::Null,
        ValueRef::Integer(v) => read_integer(v, db_type).unwrap_or(DbValue::Int64(v)),
        ValueRef::Real(v) => read_real(v, db_type).unwrap_or(DbValue::Double(v)),
        ValueRef::Text(v) => {
            let text = String::from_utf8_lossy(v);
            read_text(&text, db_type).unwrap_or_else(|| DbValue::String(text.into_owned()))
        }
        ValueRef::Blob(v) => match db_type {
            DbType::Guid if v.len() == 16 => Guid::from_byte_array(v).ok().map(DbValue::Guid),
            _ => None,
        }
        .unwrap_or_else(|| DbValue::Binary(v.to_vec())),
    }
}

fn read_integer(value: i64, db_type: DbType) -> Option<DbValue> {
    Some(match db_type {
        DbType::Boolean => DbValue::Boolean(value != 0),
        DbType::UInt64 => DbValue::UInt64(value as u64),
        DbType::Single | DbType::Double => return read_real(value as f64, db_type),
        DbType::Decimal => DbValue::Decimal(value.into()),
        // The column has the affinity NUMERIC, so a text of digits has
        // become a number.
        DbType::String => DbValue::String(value.to_string()),
        _ if db_type.is_integer() => return DbValue::from_integer(value.into(), db_type),
        _ => return read_real(value as f64, db_type),
    })
}

fn read_real(value: f64, db_type: DbType) -> Option<DbValue> {
    Some(match db_type {
        DbType::Double => DbValue::Double(value),
        DbType::Single => DbValue::Single(value as f32),
        DbType::Decimal => DbValue::Decimal(Decimal::try_from(value).ok()?),
        DbType::String => DbValue::String(format!("{value:?}")),
        DbType::DateTime => DbValue::DateTime(from_julian_day(value)?),
        DbType::DateTimeOffset => {
            DbValue::DateTimeOffset(DateTimeOffset::new_with_offset(from_julian_day(value)?, TimeSpan::default()).ok()?)
        }
        DbType::Date => DbValue::Date(DateOnly::from_date_time(from_julian_day(value)?)),
        DbType::Time => DbValue::Time(TimeOnly::from_date_time(from_julian_day(value)?)),
        DbType::TimeSpan => DbValue::TimeSpan(TimeSpan::from_days(value).ok()?),
        _ if db_type.is_integer() && value.fract() == 0.0 => DbValue::from_integer(value as i128, db_type)?,
        _ => return None,
    })
}

fn read_text(text: &str, db_type: DbType) -> Option<DbValue> {
    Some(match db_type {
        DbType::String => DbValue::String(text.to_owned()),
        DbType::Binary => DbValue::Binary(text.as_bytes().to_vec()),
        DbType::Guid => DbValue::Guid(Guid::try_parse(text)?),
        // Also `1e-7`, which SQLite makes of small numbers.
        DbType::Decimal => DbValue::Decimal(Decimal::try_parse_styles(text, NumberStyles::FLOAT).ok()??),
        // A time with an offset is converted to UTC, and one without an
        // offset is UTC when the property has one. .NET 10 does the same.
        DbType::DateTime => {
            DbValue::DateTime(DateTime::try_parse_styles(text, DateTimeStyles::ADJUST_TO_UNIVERSAL).ok()??)
        }
        DbType::DateTimeOffset => {
            DbValue::DateTimeOffset(DateTimeOffset::try_parse_styles(text, DateTimeStyles::ASSUME_UNIVERSAL).ok()??)
        }
        DbType::Date => DbValue::Date(DateOnly::try_parse(text)?),
        DbType::Time => DbValue::Time(TimeOnly::try_parse(text)?),
        DbType::TimeSpan => DbValue::TimeSpan(TimeSpan::try_parse(text)?),
        DbType::Single | DbType::Double => return read_real(text.trim().parse().ok()?, db_type),
        _ => return read_integer(text.trim().parse().ok()?, db_type),
    })
}

/// The date of a Julian day number, which SQLite's `julianday()` returns, to
/// the millisecond.
fn from_julian_day(value: f64) -> Option<DateTime> {
    const MILLISECONDS_PER_DAY: f64 = 86_400_000.0;
    /// 0001-01-01 is day 1721425.5.
    const EPOCH: i64 = 148_731_163_200_000;
    let milliseconds = (value * MILLISECONDS_PER_DAY + 0.5) as i64;
    let ticks = milliseconds.checked_sub(EPOCH)?.checked_mul(10_000)?;
    DateTime::from_ticks(ticks, DateTimeKind::Unspecified).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(value: &DbValue) -> Value {
        match to_parameter(value).unwrap().0 {
            ToSqlOutput::Owned(v) => v,
            ToSqlOutput::Borrowed(v) => v.try_into().unwrap(),
            _ => unreachable!(),
        }
    }

    fn text(value: DbValue) -> String {
        match stored(&value) {
            Value::Text(text) => text,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn formats_are_those_of_dotnet() {
        let time = DateTime::new_hms(2026, 2, 3, 4, 5, 6).unwrap();
        assert_eq!(text(DbValue::DateTime(time)), "2026-02-03 04:05:06");
        assert_eq!(text(DbValue::DateTime(time.add_ticks(1_230_000).unwrap())), "2026-02-03 04:05:06.123");
        let offset = DateTimeOffset::new_with_offset(time, TimeSpan::from_hms(5, 45, 0)).unwrap();
        assert_eq!(text(DbValue::DateTimeOffset(offset)), "2026-02-03 04:05:06+05:45");
        assert_eq!(text(DbValue::Date(DateOnly::new(2026, 2, 3).unwrap())), "2026-02-03");
        assert_eq!(text(DbValue::Time(TimeOnly::new_hms(4, 5, 6).unwrap())), "04:05:06");
        assert_eq!(text(DbValue::Time(TimeOnly::new_hms_ms(4, 5, 6, 7).unwrap())), "04:05:06.0070000");
        assert_eq!(text(DbValue::TimeSpan(TimeSpan::from_dhms(1, 2, 3, 4))), "1.02:03:04");
        for (value, expected) in [("1.50", "1.5"), ("-3", "-3.0"), ("0.00", "0.0"), ("1234567.89", "1234567.89")] {
            assert_eq!(text(DbValue::Decimal(value.parse().unwrap())), expected);
        }
        let guid = Guid::parse("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap();
        assert_eq!(text(DbValue::Guid(guid)), "0F8FAD5B-D9CB-469F-A165-70867728950E");
    }

    #[test]
    fn values_round_trip() {
        let time = DateTime::new_hms(2026, 2, 3, 4, 5, 6).unwrap().add_ticks(1_234_567).unwrap();
        for value in [
            DbValue::Null,
            DbValue::Boolean(true),
            DbValue::SByte(-1),
            DbValue::Byte(255),
            DbValue::Int16(i16::MIN),
            DbValue::UInt16(u16::MAX),
            DbValue::Int32(i32::MIN),
            DbValue::UInt32(u32::MAX),
            DbValue::Int64(i64::MIN),
            DbValue::UInt64(u64::MAX),
            DbValue::Single(0.1),
            DbValue::Double(f64::INFINITY),
            DbValue::Decimal(Decimal::MIN_VALUE),
            DbValue::Decimal("0.0000000000000000000000000001".parse().unwrap()),
            DbValue::String("a\0é".into()),
            DbValue::Binary(vec![0, 255]),
            DbValue::Guid(Guid::new_guid()),
            DbValue::DateTime(time),
            DbValue::DateTime(DateTime::MAX_VALUE),
            DbValue::DateTime(DateTime::default()),
            DbValue::DateTimeOffset(DateTimeOffset::new_with_offset(time, TimeSpan::from_hms(-3, -30, 0)).unwrap()),
            DbValue::Date(DateOnly::MAX_VALUE),
            DbValue::Time(TimeOnly::MAX_VALUE),
            DbValue::TimeSpan(TimeSpan::MIN_VALUE),
            DbValue::TimeSpan(TimeSpan::from_ticks(1)),
        ] {
            let stored = stored(&value);
            let db_type = value.db_type().unwrap_or(DbType::String);
            assert_eq!(read(ValueRef::from(&stored), db_type), value, "{stored:?}");
        }
    }

    #[test]
    fn reads_other_representations() {
        // SELECT julianday('2013-10-07 08:23:19.120')
        let expected = DateTime::parse("2013-10-07T08:23:19.120").unwrap();
        let day = 2_456_572.849_526_85;
        assert_eq!(read(ValueRef::Real(day), DbType::DateTime), DbValue::DateTime(expected));
        assert_eq!(read(ValueRef::Real(day), DbType::Date), DbValue::Date(DateOnly::from_date_time(expected)));
        assert_eq!(read(ValueRef::Real(0.5), DbType::TimeSpan), DbValue::TimeSpan(TimeSpan::from_hms(12, 0, 0)));
        assert_eq!(read(ValueRef::Integer(3), DbType::Double), DbValue::Double(3.0));
        assert_eq!(read(ValueRef::Real(3.0), DbType::Int32), DbValue::Int32(3));
        assert_eq!(read(ValueRef::Integer(12), DbType::String), DbValue::String("12".into()));
        assert_eq!(read(ValueRef::Text(b"12"), DbType::Int64), DbValue::Int64(12));
        assert_eq!(read(ValueRef::Integer(3), DbType::Decimal), DbValue::Decimal(3.into()));
        assert_eq!(read(ValueRef::Real(0.1), DbType::Decimal), DbValue::Decimal("0.1".parse().unwrap()));
        assert_eq!(read(ValueRef::Text(b"1e-7"), DbType::Decimal), DbValue::Decimal("0.0000001".parse().unwrap()));
        let guid = Guid::new_guid();
        assert_eq!(read(ValueRef::Blob(&guid.to_byte_array()), DbType::Guid), DbValue::Guid(guid));
        let read_time = |text: &str| match read(ValueRef::Text(text.as_bytes()), DbType::DateTime) {
            DbValue::DateTime(v) => (v.to_string_format("s").unwrap(), v.kind()),
            other => panic!("{other:?}"),
        };
        assert_eq!(read_time("2026-02-03 04:05:06"), ("2026-02-03T04:05:06".into(), DateTimeKind::Unspecified));
        assert_eq!(read_time("2026-02-03T04:05:06+01:00"), ("2026-02-03T03:05:06".into(), DateTimeKind::Utc));
    }

    #[test]
    fn what_does_not_fit_is_returned_as_stored() {
        assert_eq!(read(ValueRef::Integer(300), DbType::Byte), DbValue::Int64(300));
        assert_eq!(read(ValueRef::Text(b"x"), DbType::DateTime), DbValue::String("x".into()));
        assert_eq!(read(ValueRef::Text(b"x"), DbType::Int32), DbValue::String("x".into()));
        assert_eq!(read(ValueRef::Real(1e300), DbType::DateTime), DbValue::Double(1e300));
        assert_eq!(read(ValueRef::Real(1.5), DbType::Int32), DbValue::Double(1.5));
        assert!(to_parameter(&DbValue::Double(f64::NAN)).is_err());
    }
}
