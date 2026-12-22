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

#[must_use]
pub fn data_dir() -> PathBuf {
    config::home().join("data")
}

/// A moment in UTC, `2026-11-29T10:15:00Z`.
#[must_use]
pub fn format_time(utc_seconds: i64) -> String {
    let (days, rest) = (
        utc_seconds.div_euclid(86_400),
        utc_seconds.rem_euclid(86_400),
    );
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
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// The current time in UTC.
#[must_use]
pub fn timestamp() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    format_time(seconds)
}

impl Telemetry {
    #[must_use]
    pub fn new(enabled: bool) -> Telemetry {
        Telemetry::in_directory(enabled, data_dir())
    }

    #[must_use]
    pub fn in_directory(enabled: bool, dir: PathBuf) -> Telemetry {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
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
        let mut text = line.compact();
        text.push('\n');
        let result = fs::create_dir_all(&self.dir)
            .and_then(|()| {
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(self.dir.join(file))
            })
            .and_then(|mut f| f.write_all(text.as_bytes()));
        if let Err(error) = result {
            log(&format!("could not write {file}: {error}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_is_shown_in_utc() {
        assert_eq!(format_time(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_time(1_800_000_000), "2027-01-15T08:00:00Z");
        assert_eq!(format_time(1_795_000_000), "2026-11-18T11:06:40Z");
    }

    #[test]
    fn the_current_timestamp_has_the_shape_of_a_utc_iso_time() {
        let t = timestamp();
        assert_eq!(t.len(), 20, "{t}");
        assert!(
            t.starts_with("20") && t.as_bytes()[10] == b'T' && t.ends_with('Z'),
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

    #[test]
    fn lines_written_at_the_same_time_stay_apart() {
        let dir = tempfile::tempdir().unwrap();
        let log = Telemetry::in_directory(true, dir.path().into());
        let text = "x".repeat(2000);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..200 {
                        log.record("feedback.jsonl", vec![("comment", Json::str(&text))]);
                    }
                });
            }
        });
        let written = fs::read_to_string(dir.path().join("feedback.jsonl")).unwrap();
        assert_eq!(written.lines().count(), 1600);
        assert!(
            written.lines().all(|l| l.starts_with('{')
                && l.ends_with('}')
                && l.matches("\"ts\"").count() == 1)
        );
    }
}
