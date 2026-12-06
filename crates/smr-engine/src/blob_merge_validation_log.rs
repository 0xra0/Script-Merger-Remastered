//! Rotation-safe diagnostic log for blob merge validation failures.
//!
//! This is the Rust counterpart of `BlobMerging/BlobMergeValidationLog.cs`.

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// `BlobMergeValidationLog.MaximumBytes`.
pub const MAXIMUM_BYTES: u64 = 1024 * 1024;

fn log_gate() -> &'static Mutex<()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(()))
}

/// `BlobMergeValidationLog.DefaultPath`.
pub fn default_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|executable| executable.parent().map(|parent| parent.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("ScriptMergerRemastered.log")
}

/// `Record`: rotate oversized logs, cap oversized details and append the
/// failure with a timestamp. Returns the user-facing message.
pub fn record(details: &str, path: Option<&str>) -> String {
    let target = path.map(PathBuf::from).unwrap_or_else(default_path);
    let previous = PathBuf::from(format!("{}.previous", target.to_string_lossy()));

    let gate = log_gate().lock();
    let result = (|| -> Result<(), String> {
        if target.is_file() {
            let size = std::fs::metadata(&target)
                .map_err(|error| error.to_string())?
                .len();
            if size >= MAXIMUM_BYTES {
                // `File.Move(..., overwrite: true)`.
                let _ = std::fs::remove_file(&previous);
                std::fs::rename(&target, &previous).map_err(|error| error.to_string())?;
            }
        }

        let mut details = details.to_owned();
        if details.len() > (MAXIMUM_BYTES / 2) as usize {
            let mut cut = (MAXIMUM_BYTES / 2) as usize;
            while cut > 0 && !details.is_char_boundary(cut) {
                cut -= 1;
            }
            details = format!(
                "{}\n[Further diagnostics omitted from the log.]",
                &details[..cut]
            );
        }

        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&target)
            .map_err(|error| error.to_string())?;
        writeln!(file, "[{}] Blob merge validation failed", timestamp())
            .and_then(|()| writeln!(file, "{details}"))
            .and_then(|()| writeln!(file))
            .map_err(|error| error.to_string())?;
        file.flush().map_err(|error| error.to_string())?;
        Ok(())
    })();

    drop(gate);

    match result {
        Ok(()) => format!("Details were saved to {}.", target.to_string_lossy()),
        Err(error) => format!("The log could not be written: {error}"),
    }
}

/// The C# `DateTimeOffset.Now` "O" round-trip format, rendered in UTC as a
/// documented platform difference (the .NET version uses the local offset).
fn timestamp() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let total_seconds = now.as_secs() as i64;
    let nanos = now.subsec_nanos();

    let days = total_seconds.div_euclid(86_400);
    let seconds_of_day = total_seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    let fraction = format!("{nanos:09}");
    let fraction = fraction.trim_end_matches('0');
    let fraction = if fraction.is_empty() {
        String::new()
    } else {
        format!(".{fraction}")
    };

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{fraction}+00:00")
}

/// Days-from-civil (Howard Hinnant's algorithm) inverted.
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_log(tag: &str) -> PathBuf {
        static NEXT_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        std::env::temp_dir().join(format!("smr-log-{tag}-{}-{id}", std::process::id()))
    }

    #[test]
    fn appends_entries_and_rotates_oversized_logs() {
        let path = unique_log("append");
        let _ = std::fs::remove_file(&path);

        let message = record("first failure", path.to_str());
        assert!(message.contains("Details were saved to"));
        let message = record("second failure", path.to_str());
        assert!(message.contains("Details were saved to"));

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("first failure"));
        assert!(text.contains("second failure"));
        assert!(text.contains("Blob merge validation failed"));
        // Two entries separated by a blank line.
        assert_eq!(text.matches("Blob merge validation failed").count(), 2);

        // A rotated log moves to .previous and the new file starts empty.
        let previous = PathBuf::from(format!("{}.previous", path.to_string_lossy()));
        let _ = std::fs::remove_file(&previous);
        std::fs::write(&path, vec![b'x'; MAXIMUM_BYTES as usize]).unwrap();
        record("third", path.to_str());
        assert_eq!(
            std::fs::read(&previous).unwrap().len(),
            MAXIMUM_BYTES as usize
        );
        let new_text = std::fs::read_to_string(&path).unwrap();
        assert!(new_text.contains("third"));
        assert!(!new_text.contains("first failure"));

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&previous);
    }

    #[test]
    fn oversized_details_are_capped() {
        let path = unique_log("cap");
        let _ = std::fs::remove_file(&path);

        let large = "x".repeat(MAXIMUM_BYTES as usize);
        let message = record(&large, path.to_str());
        assert!(message.contains("Details were saved to"));

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[Further diagnostics omitted from the log.]"));
        // The written file stays well under the cap.
        assert!(std::fs::metadata(&path).unwrap().len() < MAXIMUM_BYTES);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn timestamps_round_trip_the_shape() {
        let value = timestamp();
        // 2026-07-13T12:34:56.123456+00:00 (fractional digits vary)
        assert!(value.starts_with(|c: char| c.is_ascii_digit()));
        assert!(value.ends_with("+00:00"));
        assert_eq!(&value[10..11], "T");
        assert!(value[10..].starts_with('T'));
    }

    #[test]
    fn civil_dates_match_known_days() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1)); // 2024-01-01
        assert_eq!(civil_from_days(20_647), (2026, 7, 13));
    }
}
