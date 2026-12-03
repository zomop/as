//! File exports: plain-text lists and RFC 4180 CSV.
//!
//! All writers replace their target atomically (write to a temporary file in
//! the same directory, flush, then rename) so an interrupted export never
//! leaves a half-written file behind.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::storage::{unix_to_rfc3339, ResultRecord};
use crate::{io_error, Result};

/// Header row of `results.csv`.
pub const CSV_HEADER: &str = "username,status,category,score,length,checked_at,attempts,note";

/// Writes one item per line and returns the number of lines written.
pub fn write_lines(path: &Path, lines: &[&str]) -> Result<usize> {
    let mut out = String::new();
    for line in lines {
        out.push_str(line);
        out.push('\n');
    }
    atomic_write(path, out.as_bytes())?;
    Ok(lines.len())
}

/// Writes the results as CSV (UTF-8, CRLF line endings) and returns the
/// number of data rows written.
pub fn write_csv(path: &Path, records: &[&ResultRecord]) -> Result<usize> {
    let mut out = String::from(CSV_HEADER);
    out.push_str("\r\n");
    for record in records {
        let fields = [
            record.username.clone(),
            record.status.as_str().to_string(),
            record.category.clone(),
            record.score.to_string(),
            record.username.chars().count().to_string(),
            unix_to_rfc3339(record.checked_at),
            record.attempts.to_string(),
            record.note.clone(),
        ];
        let cells: Vec<String> = fields.iter().map(|field| csv_field(field)).collect();
        out.push_str(&cells.join(","));
        out.push_str("\r\n");
    }
    atomic_write(path, out.as_bytes())?;
    Ok(records.len())
}

/// Quotes a CSV field when it contains a comma, quote, line break or
/// surrounding whitespace.
pub fn csv_field(value: &str) -> String {
    let needs_quotes =
        value.contains([',', '"', '\r', '\n']) || value.starts_with(' ') || value.ends_with(' ');
    if needs_quotes {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

/// Replaces `path` with `contents` atomically.
pub fn atomic_write(path: &Path, contents: &[u8]) -> Result<()> {
    let tmp = temp_path(path);
    {
        let mut file = File::create(&tmp).map_err(io_error(format!("create {}", tmp.display())))?;
        file.write_all(contents)
            .map_err(io_error(format!("write {}", tmp.display())))?;
        file.sync_all()
            .map_err(io_error(format!("flush {}", tmp.display())))?;
    }
    fs::rename(&tmp, path).map_err(io_error(format!("replace {}", path.display())))?;
    Ok(())
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".tmp");
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{test_support::temp_dir, Availability};

    fn record(username: &str, status: Availability, score: i32, note: &str) -> ResultRecord {
        ResultRecord {
            username: username.to_string(),
            status,
            category: "word".to_string(),
            score,
            checked_at: 1_700_000_000,
            attempts: 1,
            note: note.to_string(),
        }
    }

    #[test]
    fn plain_fields_are_not_quoted() {
        assert_eq!(csv_field("vex"), "vex");
        assert_eq!(csv_field(""), "");
        assert_eq!(csv_field("a b"), "a b");
    }

    #[test]
    fn special_fields_are_quoted() {
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_field("line\nbreak"), "\"line\nbreak\"");
        assert_eq!(csv_field(" padded "), "\" padded \"");
    }

    #[test]
    fn csv_has_header_crlf_and_escaped_notes() {
        let dir = temp_dir("export-csv");
        let path = dir.join("results.csv");
        let rows = [
            record("vex", Availability::Available, 70, "Available, nice pick"),
            record("ox", Availability::Taken, 80, "He said \"taken\""),
        ];
        let refs: Vec<&ResultRecord> = rows.iter().collect();
        assert_eq!(write_csv(&path, &refs).unwrap(), 2);

        let text = fs::read_to_string(&path).unwrap();
        let expected = concat!(
            "username,status,category,score,length,checked_at,attempts,note\r\n",
            "vex,available,word,70,3,2023-11-14T22:13:20Z,1,\"Available, nice pick\"\r\n",
            "ox,taken,word,80,2,2023-11-14T22:13:20Z,1,\"He said \"\"taken\"\"\"\r\n",
        );
        assert_eq!(text, expected);
        assert!(!dir.join("results.csv.tmp").exists());
    }

    #[test]
    fn empty_export_still_has_a_header() {
        let dir = temp_dir("export-empty");
        let path = dir.join("results.csv");
        assert_eq!(write_csv(&path, &[]).unwrap(), 0);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("{CSV_HEADER}\r\n")
        );
    }

    #[test]
    fn lists_are_written_one_per_line() {
        let dir = temp_dir("export-lines");
        let path = dir.join("available.txt");
        assert_eq!(write_lines(&path, &["vex", "lux"]).unwrap(), 2);
        assert_eq!(fs::read_to_string(&path).unwrap(), "vex\nlux\n");
        assert_eq!(write_lines(&path, &[]).unwrap(), 0);
        assert_eq!(fs::read_to_string(&path).unwrap(), "");
    }

    #[test]
    fn atomic_write_replaces_existing_content() {
        let dir = temp_dir("export-atomic");
        let path = dir.join("file.txt");
        atomic_write(&path, b"first").unwrap();
        atomic_write(&path, b"second").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second");
        assert!(!dir.join("file.txt.tmp").exists());
    }
}
