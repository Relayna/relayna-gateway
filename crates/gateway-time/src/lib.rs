//! UTC instants shared by the Gateway wire format and PostgreSQL TIMESTAMPTZ.
//! Only the store enables the SQLx adapter.
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::ops::{Add, Sub};
use time::{format_description::well_known::Rfc3339, Date, Duration, OffsetDateTime, UtcOffset};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "postgres", derive(sqlx::Type), sqlx(transparent))]
pub struct Timestamp(OffsetDateTime);

impl Timestamp {
    pub fn now() -> Self {
        Self(OffsetDateTime::now_utc())
    }

    pub fn midnight(date: Date) -> Self {
        Self(date.midnight().assume_utc())
    }

    pub fn from_unix_timestamp(seconds: i64) -> Option<Self> {
        OffsetDateTime::from_unix_timestamp(seconds).ok().map(Self)
    }

    pub fn unix_timestamp(self) -> i64 {
        self.0.unix_timestamp()
    }

    pub fn unix_millis(self) -> i64 {
        self.unix_timestamp() * 1000 + i64::from(self.0.millisecond())
    }

    pub fn utc(self) -> OffsetDateTime {
        self.0
    }

    pub fn to_rfc3339(self) -> String {
        self.rfc3339("+00:00")
    }

    // Preserve the released 0/3/6/9 fractional digits in JSON, cursor data
    // and explicit RFC 3339 strings, including significant trailing zeroes.
    fn rfc3339(self, zone: &str) -> String {
        let (hour, minute, second, nanos) = self.0.to_hms_nano();
        let mut text = format!("{}T{hour:02}:{minute:02}:{second:02}", self.0.date());
        if nanos != 0 {
            use std::fmt::Write;
            let (value, width) = if nanos.is_multiple_of(1_000_000) {
                (nanos / 1_000_000, 3)
            } else if nanos.is_multiple_of(1_000) {
                (nanos / 1_000, 6)
            } else {
                (nanos, 9)
            };
            write!(text, ".{value:0width$}").unwrap();
        }
        text.push_str(zone);
        text
    }
}

impl std::str::FromStr for Timestamp {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        OffsetDateTime::parse(value, &Rfc3339)
            .map_err(|_| "expected an RFC 3339 timestamp")?
            .checked_to_offset(UtcOffset::UTC)
            .map(Self)
            .ok_or("timestamp outside UTC range")
    }
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.rfc3339("Z"))
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

impl Add<Duration> for Timestamp {
    type Output = Self;
    fn add(self, rhs: Duration) -> Self {
        Self(self.0 + rhs)
    }
}

impl Sub<Duration> for Timestamp {
    type Output = Self;
    fn sub(self, rhs: Duration) -> Self {
        Self(self.0 - rhs)
    }
}

impl Sub for Timestamp {
    type Output = Duration;
    fn sub(self, rhs: Self) -> Duration {
        self.0 - rhs.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn previous_wire_precision_and_utc_offsets_round_trip() {
        for fraction in ["", ".100", ".012340", ".123456700"] {
            let local = format!("2024-03-01T01:15:00{fraction}+02:00");
            let expected = format!("2024-02-29T23:15:00{fraction}");
            let ts: Timestamp = serde_json::from_value(serde_json::json!(local)).unwrap();
            assert_eq!(ts.to_rfc3339(), format!("{expected}+00:00"));
            let json = serde_json::to_string(&ts).unwrap();
            assert_eq!(json, format!(r#""{expected}Z""#));
            assert_eq!(serde_json::from_str::<Timestamp>(&json).unwrap(), ts);
            assert_eq!(ts.utc().hour(), 23);
        }
        for invalid in [
            "2026-02-29T00:00:00Z",
            "2026-01-01T00:00:00",
            "9999-12-31T23:59:59-01:00",
        ] {
            assert!(invalid.parse::<Timestamp>().is_err());
        }
    }

    #[test]
    fn unix_units_and_calendar_boundaries() {
        let epoch = Timestamp::from_unix_timestamp(0).unwrap();
        assert_eq!(epoch, Timestamp::midnight(date!(1970 - 01 - 01)));
        let previous = epoch - Duration::nanoseconds(1);
        assert_eq!(previous.unix_timestamp(), -1);
        assert_eq!(previous.unix_millis(), -1);
        assert_eq!(epoch - previous, Duration::nanoseconds(1));
        assert_eq!(
            epoch + Duration::milliseconds(1300),
            Timestamp::from_unix_timestamp(1).unwrap() + Duration::milliseconds(300)
        );
        assert!(Timestamp::from_unix_timestamp(i64::MAX).is_none());
        assert!(Timestamp::now() > epoch);
    }
}
