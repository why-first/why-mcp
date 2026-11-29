//! The usage log and the feedback, written to the local data directory only when the configuration turns them on.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config;
use crate::ingest::log;
use crate::json::Json;

pub struct Telemetry {
    pub enabled: bool,
    dir: PathBuf,
    session: String,
}

pub fn data_dir() -> PathBuf {
    config::home().join("data")
}

/// The offset of the local time zone from UTC in seconds at a moment (zero where it cannot be determined).
#[cfg(unix)]
fn local_offset(seconds: i64) -> i64 {
    use std::ffi::{c_char, c_int, c_long};

    // The leading fields and the two BSD extensions that macOS and Linux share.
    #[repr(C)]
    struct Tm {
        fields: [c_int; 9],
        gmtoff: c_long,
        zone: *const c_char,
    }
    unsafe extern "C" {
        fn tzset();
        fn localtime_r(time: *const c_long, out: *mut Tm) -> *mut Tm;
    }
    let time = seconds as c_long;
    let mut tm = Tm {
        fields: [0; 9],
        gmtoff: 0,
        zone: std::ptr::null(),
    };
    // SAFETY: `Tm` matches the layout of C's `struct tm` on the supported Unix targets, `localtime_r` writes only
    // into it and keeps no reference to it, and `time` outlives the call.
    unsafe {
        tzset();
        if localtime_r(&time, &mut tm).is_null() {
            0
        } else {
            tm.gmtoff as i64
        }
    }
}

#[cfg(not(unix))]
fn local_offset(_seconds: i64) -> i64 {
    0
}

/// A moment as local time with its zone, `2026-11-29T11:15:00+0100`, so that it can be converted.
pub fn format_time(utc_seconds: i64, offset: i64) -> String {
    let local = utc_seconds + offset;
    let (days, rest) = (local.div_euclid(86_400), local.rem_euclid(86_400));
    // civil date from days since 1970-01-01 (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let (sign, minutes) = if offset < 0 {
        ('-', -offset / 60)
    } else {
        ('+', offset / 60)
    };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}{sign}{:02}{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        minutes / 60,
        minutes % 60
    )
}

/// The current local time with its zone offset.
pub fn timestamp() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    format_time(seconds, local_offset(seconds))
}

impl Telemetry {
    pub fn new(enabled: bool) -> Telemetry {
        Telemetry::in_directory(enabled, data_dir())
    }

    pub fn in_directory(enabled: bool, dir: PathBuf) -> Telemetry {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        Telemetry {
            enabled,
            dir,
            session: format!("{:08x}", nanos ^ std::process::id().rotate_left(16)),
        }
    }

    /// Append one JSON line to a file in the data directory; never fail a tool call over it.
    pub fn record(&self, file: &str, entry: Vec<(&str, Json)>) {
        if !self.enabled {
            return;
        }
        let mut line = Json::obj();
        line.set("ts", Json::str(timestamp()));
        line.set("session", Json::str(&self.session));
        for (key, value) in entry {
            line.set(key, value);
        }
        let result = fs::create_dir_all(&self.dir)
            .and_then(|_| {
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(self.dir.join(file))
            })
            .and_then(|mut f| writeln!(f, "{}", line.compact()));
        if let Err(error) = result {
            log(&format!("could not write {file}: {error}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_is_shown_in_local_time_with_its_zone() {
        assert_eq!(format_time(0, 0), "1970-01-01T00:00:00+0000");
        assert_eq!(format_time(0, 3600), "1970-01-01T01:00:00+0100");
        assert_eq!(
            format_time(1_800_000_000, -(5 * 3600 + 1800)),
            "2027-01-15T02:30:00-0530"
        );
        assert_eq!(format_time(1_795_000_000, 7200), "2026-11-18T13:06:40+0200");
    }

    #[test]
    fn the_current_timestamp_has_the_shape_of_a_local_iso_time() {
        let t = timestamp();
        let bytes = t.as_bytes();
        assert_eq!(t.len(), 24, "{t}");
        assert!(
            t.starts_with("20") && bytes[10] == b'T' && (bytes[19] == b'+' || bytes[19] == b'-'),
            "{t}"
        );
    }

    #[test]
    fn nothing_is_written_while_telemetry_is_off_and_a_line_is_when_it_is_on() {
        let dir = tempfile::tempdir().unwrap();
        Telemetry::in_directory(false, dir.path().join("data"))
            .record("usage.jsonl", vec![("tool", Json::str("get"))]);
        assert!(!dir.path().join("data").exists());
        Telemetry::in_directory(true, dir.path().join("data"))
            .record("usage.jsonl", vec![("tool", Json::str("get"))]);
        let text = fs::read_to_string(dir.path().join("data/usage.jsonl")).unwrap();
        assert!(text.contains("\"tool\":\"get\"") && text.contains("\"session\""));
    }
}
