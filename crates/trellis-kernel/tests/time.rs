//! Host tests for wall-clock support (P1-3): unix→UTC conversion and
//! timestamped log lines.

use trellis_kernel::log::{Level, Logger};
use trellis_kernel::time::unix_to_utc;
use trellis_kernel::{Clock, Output};

#[test]
fn unix_epoch_is_1970_01_01() {
    assert_eq!(unix_to_utc(0), [1970, 1, 1, 0, 0, 0]);
}

#[test]
fn known_timestamps_convert_correctly() {
    // 2023-11-14 22:13:20 UTC
    assert_eq!(unix_to_utc(1_700_000_000), [2023, 11, 14, 22, 13, 20]);
    // 2026-01-01 00:00:00 UTC (today, per environment clock)
    assert_eq!(unix_to_utc(1_767_225_600), [2026, 1, 1, 0, 0, 0]);
    // Leap day: 2024-02-29 12:00:00 UTC
    assert_eq!(unix_to_utc(1_709_164_800 + 43_200), [2024, 2, 29, 12, 0, 0]);
    // Year boundary: 2025-12-31 23:59:59 UTC
    assert_eq!(unix_to_utc(1_767_225_599), [2025, 12, 31, 23, 59, 59]);
}

struct Capture {
    buf: String,
}

impl Output for Capture {
    fn write_str(&mut self, s: &str) {
        self.buf.push_str(s);
    }
}

struct FixedClock(u64);

impl Clock for FixedClock {
    fn now(&self) -> u64 {
        self.0
    }
}

#[test]
fn log_lines_gain_utc_timestamp_when_clock_fitted() {
    let mut cap = Capture { buf: String::new() };
    {
        let mut logger = Logger::new(&mut cap);
        logger.set_clock(&FixedClock(1_700_000_000));
        logger.line(Level::Info, "hello");
        logger.line(Level::Error, "bad");
    }
    assert!(cap.buf.contains("[2023-11-14 22:13:20Z] INFO hello\r\n"));
    assert!(cap.buf.contains("[2023-11-14 22:13:20Z] ERROR bad\r\n"));
}

#[test]
fn log_lines_untimestamped_without_clock() {
    let mut cap = Capture { buf: String::new() };
    {
        let mut logger = Logger::new(&mut cap);
        logger.line(Level::Info, "hello");
    }
    assert!(cap.buf.contains("INFO hello\r\n"));
    assert!(!cap.buf.contains('['));
}
