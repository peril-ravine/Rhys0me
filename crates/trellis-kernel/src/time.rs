//! Unix-epoch → UTC civil time conversion.
//!
//! No libc, no alloc — Howard Hinnant's `civil_from_days` algorithm.
//! Used to stamp log lines; correctness is host-tested.

/// Convert seconds since the Unix epoch to `[year, month, day, hour,
/// minute, second]` in UTC. Valid for the full u64 range (year may
/// exceed u32 in the far future — callers format defensively).
pub fn unix_to_utc(secs: u64) -> [u32; 6] {
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;

    // civil_from_days: days since 1970-01-01 → y/m/d.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };

    [
        y as u32,
        m as u32,
        d as u32,
        (sod / 3600) as u32,
        ((sod % 3600) / 60) as u32,
        (sod % 60) as u32,
    ]
}
