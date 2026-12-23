use serde_json::Value;

/// .NET `DateTime.UnixEpoch.Ticks` (`1970-01-01T00:00:00Z` in 100 ns ticks since `0001-01-01`).
pub const DOTNET_UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
/// Number of 100 ns .NET ticks per second.
pub const DOTNET_TICKS_PER_SECOND: i64 = 10_000_000;
/// Number of 100 ns .NET ticks per day.
pub const DOTNET_TICKS_PER_DAY: i64 = 86_400 * DOTNET_TICKS_PER_SECOND;
/// Maximum valid .NET `DateTime` ticks (`9999-12-31T23:59:59.9999999Z`).
pub const DOTNET_MAX_TICKS: i64 = 3_155_378_975_999_999_999;

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Howard Hinnant's exact civil-date to days-since-Unix-epoch (`1970-01-01`) algorithm.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let mp = m + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`]: days-since-Unix-epoch to `(year, month, day)`.
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    if m <= 2 {
        y += 1;
    }
    (y, m as u32, d as u32)
}

fn unix_seconds_f64_to_ticks(secs: f64) -> Result<i64, String> {
    if !secs.is_finite() {
        return Err("virtual clock start Unix timestamp must be a finite number.".into());
    }
    // Split whole and fractional seconds before adding DOTNET_UNIX_EPOCH_TICKS (which exceeds
    // 2^53) in i128 so f64 rounding never perturbs exact sub-second timestamps.
    let whole = secs.trunc();
    if !whole.is_finite() || whole < -62_135_596_800.0 || whole > 253_402_300_800.0 {
        return Err(format!(
            "virtual clock start Unix timestamp '{secs}' is outside valid DateTime range (0001..=9999)."
        ));
    }
    let whole_secs = whole as i128;
    let frac_ticks = ((secs - whole) * (DOTNET_TICKS_PER_SECOND as f64)).round() as i128;
    let total = i128::from(DOTNET_UNIX_EPOCH_TICKS)
        + whole_secs * i128::from(DOTNET_TICKS_PER_SECOND)
        + frac_ticks;
    if !(0..=i128::from(DOTNET_MAX_TICKS)).contains(&total) {
        return Err(format!(
            "virtual clock start Unix timestamp '{secs}' is outside valid DateTime range (0001..=9999)."
        ));
    }
    Ok(total as i64)
}

fn parse_exact_uint(slice: &str, expected_len: usize) -> Option<u32> {
    if slice.len() != expected_len || !slice.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    slice.parse::<u32>().ok()
}

/// Parses an explicit virtual wall clock start string into UTC .NET ticks (`0..=DOTNET_MAX_TICKS`).
///
/// Accepts either:
/// - ISO-8601 UTC / offset timestamps (e.g. `2026-01-01T23:59:55Z`,
///   `2026-01-01T23:59:55.1234567Z`, `2026-01-02T02:59:55+03:00`, or date-only `2026-01-01`), or
/// - Unix seconds as integer or decimal string (e.g. `1767311995` or `1767311995.5`).
pub fn parse_virtual_clock_start_str(raw: &str) -> Result<i64, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(
            "virtual_clock_start cannot be empty; expected ISO-8601 UTC timestamp or Unix seconds."
                .into(),
        );
    }
    if !s.is_ascii() {
        return Err(format!(
            "Invalid virtual_clock_start '{raw}': expected ASCII ISO-8601 UTC timestamp or Unix seconds."
        ));
    }

    // Numeric Unix seconds (integer or decimal, optional leading +/-).
    let looks_numeric = !s.contains('T')
        && !s.contains('t')
        && !s.contains(':')
        && !s.contains('Z')
        && !s.contains('z')
        && !(s.len() >= 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-');
    if looks_numeric {
        if let Ok(int_secs) = s.parse::<i64>() {
            let scaled = int_secs
                .checked_mul(DOTNET_TICKS_PER_SECOND)
                .and_then(|d| DOTNET_UNIX_EPOCH_TICKS.checked_add(d))
                .filter(|t| (0..=DOTNET_MAX_TICKS).contains(t))
                .ok_or_else(|| {
                    format!(
                        "virtual_clock_start '{raw}' is outside valid DateTime range (0001..=9999)."
                    )
                })?;
            return Ok(scaled);
        }
        if let Ok(float_secs) = s.parse::<f64>() {
            return unix_seconds_f64_to_ticks(float_secs);
        }
    }

    // ISO-8601: YYYY-MM-DD[T|t| HH:MM:SS[.fffffff](Z|z|+HH:MM|-HH:MM|+HHMM|-HHMM)]
    if s.len() < 10 || s.as_bytes()[4] != b'-' || s.as_bytes()[7] != b'-' {
        return Err(format!(
            "invalid virtual_clock_start '{raw}': expected ISO-8601 UTC timestamp (e.g. '2026-01-01T23:59:55Z') or Unix seconds."
        ));
    }
    let year = parse_exact_uint(&s[0..4], 4)
        .ok_or_else(|| format!("invalid year in virtual_clock_start '{raw}'"))?
        as i64;
    let month = parse_exact_uint(&s[5..7], 2)
        .ok_or_else(|| format!("invalid month in virtual_clock_start '{raw}'"))?;
    let day = parse_exact_uint(&s[8..10], 2)
        .ok_or_else(|| format!("invalid day in virtual_clock_start '{raw}'"))?;
    if !(1..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
    {
        return Err(format!(
            "invalid calendar date in virtual_clock_start '{raw}'"
        ));
    }

    let (hour, minute, second, frac_ticks, tz_offset_secs): (u32, u32, u32, i64, i64) = if s.len()
        == 10
    {
        (0, 0, 0, 0, 0)
    } else {
        let sep = s.as_bytes()[10];
        if sep != b'T' && sep != b't' && sep != b' ' {
            return Err(format!(
                "invalid date/time separator in virtual_clock_start '{raw}'"
            ));
        }
        let rest = &s[11..];
        if rest.len() < 8 || rest.as_bytes()[2] != b':' || rest.as_bytes()[5] != b':' {
            return Err(format!(
                "invalid time portion in virtual_clock_start '{raw}': expected HH:MM:SS"
            ));
        }
        let h = parse_exact_uint(&rest[0..2], 2)
            .ok_or_else(|| format!("invalid hour in virtual_clock_start '{raw}'"))?;
        let m = parse_exact_uint(&rest[3..5], 2)
            .ok_or_else(|| format!("invalid minute in virtual_clock_start '{raw}'"))?;
        let sec = parse_exact_uint(&rest[6..8], 2)
            .ok_or_else(|| format!("invalid second in virtual_clock_start '{raw}'"))?;
        if h > 23 || m > 59 || sec > 59 {
            return Err(format!(
                "invalid time-of-day in virtual_clock_start '{raw}'"
            ));
        }

        let mut tail = &rest[8..];
        let mut frac = 0i64;
        if let Some(after_dot) = tail.strip_prefix('.') {
            let digits_len = after_dot.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits_len == 0 {
                return Err(format!(
                    "invalid fractional seconds in virtual_clock_start '{raw}'"
                ));
            }
            let digits = &after_dot[..digits_len];
            // Convert fractional seconds to 100 ns ticks (7 decimal digits), rounding half-up.
            let mut ticks_val = 0i64;
            for (i, b) in digits.bytes().enumerate() {
                if i < 7 {
                    ticks_val = ticks_val * 10 + i64::from(b - b'0');
                } else if i == 7 && (b - b'0') >= 5 {
                    ticks_val += 1;
                }
            }
            for _ in digits_len..7 {
                ticks_val *= 10;
            }
            frac = ticks_val;
            tail = &after_dot[digits_len..];
        }

        let offset_secs = if tail == "Z" || tail == "z" {
            0i64
        } else if tail.starts_with('+') || tail.starts_with('-') {
            let sign = if tail.starts_with('+') { 1i64 } else { -1i64 };
            let tz = &tail[1..];
            let (oh, om) = if tz.len() == 5 && tz.as_bytes()[2] == b':' {
                (
                    parse_exact_uint(&tz[0..2], 2),
                    parse_exact_uint(&tz[3..5], 2),
                )
            } else if tz.len() == 4 {
                (
                    parse_exact_uint(&tz[0..2], 2),
                    parse_exact_uint(&tz[2..4], 2),
                )
            } else {
                (None, None)
            };
            let (Some(oh), Some(om)) = (oh, om) else {
                return Err(format!(
                    "invalid timezone offset in virtual_clock_start '{raw}': expected 'Z' or '+HH:MM'/'-HH:MM'"
                ));
            };
            if oh > 14 || om > 59 || (oh == 14 && om > 0) {
                return Err(format!(
                    "timezone offset out of range in virtual_clock_start '{raw}'"
                ));
            }
            sign * (i64::from(oh) * 3600 + i64::from(om) * 60)
        } else {
            return Err(format!(
                "missing UTC indicator or timezone offset in virtual_clock_start '{raw}': append 'Z' (e.g. '2026-01-01T23:59:55Z')"
            ));
        };

        (h, m, sec, frac, offset_secs)
    };

    let days = days_from_civil(year, month, day);
    let secs_since_epoch = days
        .checked_mul(86_400)
        .and_then(|s| {
            s.checked_add(i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second))
        })
        .and_then(|s| s.checked_sub(tz_offset_secs))
        .ok_or_else(|| format!("virtual_clock_start '{raw}' overflows timestamp range"))?;

    let ticks = secs_since_epoch
        .checked_mul(DOTNET_TICKS_PER_SECOND)
        .and_then(|d| DOTNET_UNIX_EPOCH_TICKS.checked_add(d))
        .and_then(|t| t.checked_add(frac_ticks))
        .filter(|t| (0..=DOTNET_MAX_TICKS).contains(t))
        .ok_or_else(|| {
            format!("virtual_clock_start '{raw}' is outside valid DateTime range (0001..=9999).")
        })?;
    Ok(ticks)
}

/// Parses an MCP JSON `virtual_clock_start` argument (ISO-8601 string or Unix seconds number/string).
pub fn parse_virtual_clock_start_json(value: &Value) -> Result<i64, String> {
    match value {
        Value::String(s) => parse_virtual_clock_start_str(s),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.checked_mul(DOTNET_TICKS_PER_SECOND)
                    .and_then(|d| DOTNET_UNIX_EPOCH_TICKS.checked_add(d))
                    .filter(|t| (0..=DOTNET_MAX_TICKS).contains(t))
                    .ok_or_else(|| {
                        format!(
                            "virtual_clock_start '{i}' is outside valid DateTime range (0001..=9999)."
                        )
                    })
            } else if let Some(u) = n.as_u64() {
                i64::try_from(u)
                    .ok()
                    .and_then(|i| i.checked_mul(DOTNET_TICKS_PER_SECOND))
                    .and_then(|d| DOTNET_UNIX_EPOCH_TICKS.checked_add(d))
                    .filter(|t| (0..=DOTNET_MAX_TICKS).contains(t))
                    .ok_or_else(|| {
                        format!(
                            "virtual_clock_start '{u}' is outside valid DateTime range (0001..=9999)."
                        )
                    })
            } else if let Some(f) = n.as_f64() {
                unix_seconds_f64_to_ticks(f)
            } else {
                Err("Parameter 'virtual_clock_start' must be an ISO-8601 UTC string or finite Unix seconds number.".into())
            }
        }
        _ => Err(
            "Parameter 'virtual_clock_start' must be an ISO-8601 UTC string or Unix seconds number."
                .into(),
        ),
    }
}

/// Formats UTC .NET ticks (`0..=DOTNET_MAX_TICKS`) as a canonical ISO-8601 UTC string.
pub fn format_utc_ticks_iso8601(ticks: i64) -> String {
    let clamped = ticks.clamp(0, DOTNET_MAX_TICKS);
    let delta_from_epoch = clamped - DOTNET_UNIX_EPOCH_TICKS;
    let days = delta_from_epoch.div_euclid(DOTNET_TICKS_PER_DAY);
    let rem_day_ticks = delta_from_epoch.rem_euclid(DOTNET_TICKS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let total_secs = rem_day_ticks / DOTNET_TICKS_PER_SECOND;
    let frac_ticks = rem_day_ticks % DOTNET_TICKS_PER_SECOND;
    let hour = total_secs / 3600;
    let minute = (total_secs % 3600) / 60;
    let second = total_secs % 60;
    if frac_ticks == 0 {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
    } else {
        let mut frac = format!("{frac_ticks:07}");
        while frac.ends_with('0') {
            frac.pop();
        }
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{frac}Z")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_iso8601_and_unix_timestamps_and_round_trips() {
        let epoch = parse_virtual_clock_start_str("1970-01-01T00:00:00Z").unwrap();
        assert_eq!(epoch, DOTNET_UNIX_EPOCH_TICKS);
        assert_eq!(format_utc_ticks_iso8601(epoch), "1970-01-01T00:00:00Z");

        let min_ticks = parse_virtual_clock_start_str("0001-01-01T00:00:00Z").unwrap();
        assert_eq!(min_ticks, 0);
        assert_eq!(format_utc_ticks_iso8601(min_ticks), "0001-01-01T00:00:00Z");

        let max_ticks = parse_virtual_clock_start_str("9999-12-31T23:59:59.9999999Z").unwrap();
        assert_eq!(max_ticks, DOTNET_MAX_TICKS);
        assert_eq!(
            format_utc_ticks_iso8601(max_ticks),
            "9999-12-31T23:59:59.9999999Z"
        );

        let midnight_test = parse_virtual_clock_start_str("2026-01-01T23:59:55Z").unwrap();
        assert_eq!(
            format_utc_ticks_iso8601(midnight_test),
            "2026-01-01T23:59:55Z"
        );
        assert_eq!(
            format_utc_ticks_iso8601(midnight_test + 10 * DOTNET_TICKS_PER_SECOND),
            "2026-01-02T00:00:05Z"
        );

        // Positive/negative timezone offsets convert cleanly to UTC.
        let with_offset = parse_virtual_clock_start_str("2026-01-02T02:59:55+03:00").unwrap();
        assert_eq!(with_offset, midnight_test);

        // Leap year valid vs invalid.
        let leap = parse_virtual_clock_start_str("2024-02-29T12:00:00Z").unwrap();
        assert_eq!(format_utc_ticks_iso8601(leap), "2024-02-29T12:00:00Z");
        assert!(parse_virtual_clock_start_str("2026-02-29T12:00:00Z").is_err());

        // Unix seconds (string and JSON number, integer and fractional).
        assert_eq!(parse_virtual_clock_start_str("0").unwrap(), epoch);
        assert_eq!(parse_virtual_clock_start_json(&json!(0)).unwrap(), epoch);
        let unix_2026 = (midnight_test - DOTNET_UNIX_EPOCH_TICKS) / DOTNET_TICKS_PER_SECOND;
        assert_eq!(
            parse_virtual_clock_start_str(&unix_2026.to_string()).unwrap(),
            midnight_test
        );
        assert_eq!(
            parse_virtual_clock_start_json(&json!(unix_2026)).unwrap(),
            midnight_test
        );
        let half = parse_virtual_clock_start_json(&json!(1.5)).unwrap();
        assert_eq!(format_utc_ticks_iso8601(half), "1970-01-01T00:00:01.5Z");

        // Reject ambiguous local-only timestamps (no Z/offset), garbage, and non-ASCII UTF-8
        // inputs at fixed-offset slice boundaries without panicking.
        assert!(parse_virtual_clock_start_str("2026-01-01T23:59:55").is_err());
        assert!(parse_virtual_clock_start_str("not-a-date").is_err());
        assert!(parse_virtual_clock_start_str("2026-01-0é").is_err());
        assert!(parse_virtual_clock_start_str("2026-01-01T12:34:5é").is_err());
        assert!(parse_virtual_clock_start_str("2026-01-01T12:34:56+0é0").is_err());
        assert!(parse_virtual_clock_start_json(&json!(true)).is_err());
    }
}
