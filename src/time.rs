//! 日時の変換。時刻はすべて UNIX 時間の秒（UTC）で扱う。

use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::System::SystemInformation::GetLocalTime;

/// 今の地方時の時刻（`HH:MM:SS`）。コンソールに書く行の頭に付ける。
pub fn local_clock() -> String {
    let now = unsafe { GetLocalTime() };
    format!("{:02}:{:02}:{:02}", now.wHour, now.wMinute, now.wSecond)
}

/// 地方時の日時（分まで）。値の範囲は `new` で確かめる。
#[cfg_attr(not(test), allow(dead_code))] // ポップアップの日時の表示で使う
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    year: u16,
    month: u16,
    day: u16,
    weekday: u16,
    hour: u16,
    minute: u16,
}

#[cfg_attr(not(test), allow(dead_code))]
impl LocalTime {
    /// 月は 1〜12、日は 1〜その月の日数、曜日は 0（日曜）〜6、時は 0〜23、分は 0〜59。範囲の外なら `None`。
    pub fn new(year: u16, month: u16, day: u16, weekday: u16, hour: u16, minute: u16) -> Option<LocalTime> {
        let valid = (1..=12).contains(&month)
            && day >= 1
            && i64::from(day) <= days_in_month(i64::from(year), i64::from(month))
            && weekday <= 6
            && hour <= 23
            && minute <= 59;
        valid.then_some(LocalTime { year, month, day, weekday, hour, minute })
    }

    pub fn month(self) -> u16 {
        self.month
    }

    pub fn day(self) -> u16 {
        self.day
    }

    /// 0（日曜）〜6（土曜）。
    pub fn weekday(self) -> u16 {
        self.weekday
    }

    pub fn hour(self) -> u16 {
        self.hour
    }

    pub fn minute(self) -> u16 {
        self.minute
    }

    pub fn same_day(self, other: LocalTime) -> bool {
        (self.year, self.month, self.day) == (other.year, other.month, other.day)
    }
}

/// 今の時刻（UNIX 時間の秒）。
pub fn now_unix() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX),
        Err(before) => -i64::try_from(before.duration().as_secs()).unwrap_or(i64::MAX),
    }
}

/// RFC 3339 の日時（例: `2026-01-02T03:04:05.678+00:00`、`2026-01-02T03:04:05Z`）を UNIX 時間の秒にする。
/// 秒未満は切り捨てる。形が違えば `None`。
pub fn parse_rfc3339(text: &str) -> Option<i64> {
    // 以下はバイトの位置で切り出すので、ASCII 以外を先に断る（全角の数字などで文字の途中を切らない）。
    if !text.is_ascii() {
        return None;
    }
    let bytes = text.as_bytes();
    if bytes.len() < 20 || bytes[4] != b'-' || bytes[7] != b'-' || !matches!(bytes[10], b'T' | b't' | b' ') {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let year = digits(&text[0..4])?;
    let month = digits(&text[5..7])?;
    let day = digits(&text[8..10])?;
    let hour = digits(&text[11..13])?;
    let minute = digits(&text[14..16])?;
    let second = digits(&text[17..19])?;
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }

    let mut rest = &text[19..];
    if let Some(fraction) = rest.strip_prefix('.') {
        let end = fraction.find(|c: char| !c.is_ascii_digit()).unwrap_or(fraction.len());
        if end == 0 {
            return None;
        }
        rest = &fraction[end..];
    }
    let offset = match rest {
        "Z" | "z" => 0,
        _ => {
            let rb = rest.as_bytes();
            if rb.len() != 6 || !matches!(rb[0], b'+' | b'-') || rb[3] != b':' {
                return None;
            }
            let hours = digits(&rest[1..3])?;
            let minutes = digits(&rest[4..6])?;
            if hours > 23 || minutes > 59 {
                return None;
            }
            let magnitude = hours * 3600 + minutes * 60;
            if rb[0] == b'-' { -magnitude } else { magnitude }
        }
    };

    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

fn digits(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// 1970-01-01 からの日数（グレゴリオ暦）。
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_offset_and_fraction() {
        // 2026-09-05T12:59:59Z = 1788613199
        assert_eq!(parse_rfc3339("2026-09-05T12:59:59.966454+00:00"), Some(1_788_613_199));
        assert_eq!(parse_rfc3339("2026-09-05T12:59:59Z"), Some(1_788_613_199));
        assert_eq!(parse_rfc3339("2026-09-05T21:59:59+09:00"), Some(1_788_613_199));
        assert_eq!(parse_rfc3339("2026-09-05T07:59:59-05:00"), Some(1_788_613_199));
    }

    #[test]
    fn epoch_and_leap_day() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("2024-02-29T00:00:00Z"), Some(1_709_164_800));
        assert_eq!(parse_rfc3339("2023-02-29T00:00:00Z"), None);
    }

    #[test]
    fn local_time_ranges() {
        assert!(LocalTime::new(2024, 2, 29, 4, 23, 59).is_some());
        assert!(LocalTime::new(2026, 12, 31, 4, 0, 0).is_some());
        for (month, day, weekday, hour, minute) in [
            (0, 1, 0, 0, 0),
            (13, 1, 0, 0, 0),
            (2, 29, 0, 0, 0),
            (4, 31, 0, 0, 0),
            (1, 0, 0, 0, 0),
            (1, 1, 7, 0, 0),
            (1, 1, 0, 24, 0),
            (1, 1, 0, 0, 60),
        ] {
            assert_eq!(
                LocalTime::new(2026, month, day, weekday, hour, minute),
                None,
                "{month} {day} {weekday} {hour} {minute}"
            );
        }
    }

    #[test]
    fn rejects_malformed() {
        for text in [
            "",
            "2026-09-05",
            "2026-09-05T12:59:59",
            "2026-13-05T12:59:59Z",
            "2026-09-05T24:00:00Z",
            "2026-09-05T12:59:59.Z",
            "2026-09-05T12:59:59+0900",
            "2026-09-05T12:59:59+09:00x",
            "２０２６-09-05T12:59:59Z",
        ] {
            assert_eq!(parse_rfc3339(text), None, "{text}");
        }
    }
}
