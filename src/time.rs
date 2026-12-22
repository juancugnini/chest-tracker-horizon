//! UTC times as the sync protocol writes them: `2026-01-31T12:00:00.123456789Z`.
use std::time::{SystemTime, UNIX_EPOCH};

fn text(secs: i64, nanos: u32) -> String {
    let days = secs.div_euclid(86400);
    let s = secs.rem_euclid(86400);
    // Civil date from days since 1970 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{nanos:09}Z", s / 3600, s / 60 % 60, s % 60)
}

pub fn now() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    text(d.as_secs() as i64, d.subsec_nanos())
}

/// The same time with nine decimals, or None when it isn't one.
pub fn canonical(s: &str) -> Option<String> {
    let s = s.strip_suffix('Z').or_else(|| s.strip_suffix("+00:00"))?;
    let (base, frac) = s.split_once('.').unwrap_or((s, ""));
    let shape = base.len() == 19
        && base.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            10 => b == b'T',
            13 | 16 => b == b':',
            _ => b.is_ascii_digit(),
        });
    (shape && frac.len() <= 9 && frac.bytes().all(|b| b.is_ascii_digit())).then(|| format!("{base}.{frac:0<9}Z"))
}

/// A moment after `s` (one microsecond, or the next second at the very end of one).
pub fn just_after(s: &str) -> String {
    let Some((base, frac)) = s.trim_end_matches('Z').split_once('.') else { return now() };
    let nanos = frac.parse::<u32>().unwrap_or(0) + 1000;
    if nanos < 1_000_000_000 {
        return format!("{base}.{nanos:09}Z");
    }
    let n = |r: std::ops::Range<usize>| base.get(r).and_then(|t| t.parse::<i64>().ok()).unwrap_or(0);
    let (y, m, d) = (n(0..4), n(5..7), n(8..10));
    let y2 = if m <= 2 { y - 1 } else { y };
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let (era, yoe) = (y2.div_euclid(400), y2.rem_euclid(400));
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    text(days * 86400 + n(11..13) * 3600 + n(14..16) * 60 + n(17..19) + 1, nanos - 1_000_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(text(0, 5), "1970-01-01T00:00:00.000000005Z");
        assert_eq!(text(1_709_210_096, 0), "2024-02-29T12:34:56.000000000Z");
        assert_eq!(canonical("2024-02-29T12:34:56Z").unwrap(), text(1_709_210_096, 0));
        assert_eq!(canonical("2024-02-29T12:34:56.12Z").unwrap(), text(1_709_210_096, 120_000_000));
        assert!(canonical("yesterday").is_none());
        assert_eq!(just_after("2023-12-31T23:59:59.999999999Z"), "2024-01-01T00:00:00.000000999Z");
        assert_eq!(just_after("2024-01-01T00:00:00.000000000Z"), "2024-01-01T00:00:00.000001000Z");
        assert!(now().as_str() > "2025");
    }
}
