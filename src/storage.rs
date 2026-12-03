//! Persistent storage for candidates and availability results.
//!
//! `data/results.db` is a dependency-free, append-only record store. Each line
//! is a tab-separated record protected by a CRC-32 checksum:
//!
//! ```text
//! puh-username-finder results.db v1
//! <crc32>\tR\t<username>\t<status>\t<category>\t<score>\t<checked_at>\t<attempts>\t<note>
//! <crc32>\tM\tbrowser_budget\t<day>\t<count>
//! ```
//!
//! Fields are percent-encoded so they can never contain tabs or line breaks.
//! The last record for a username wins, damaged lines are skipped and counted,
//! and the file is compacted automatically once it grows too large. The text
//! lists and `results.csv` are derived from this database by
//! [`Store::export_all`].

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::export;
use crate::generator;
use crate::ranking::{self, Ranked};
use crate::{io_error, Error, Result};

/// First line of `results.db`.
pub const DB_HEADER: &str = "puh-username-finder results.db v1";
/// File that stores the ranked candidate queue.
pub const CANDIDATES_FILE: &str = "candidates.txt";
/// File that stores the CSV export.
pub const CSV_FILE: &str = "results.csv";
/// File that stores the record database.
pub const DB_FILE: &str = "results.db";

/// Outcome of checking one username.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Availability {
    Available,
    Taken,
    Invalid,
    Unknown,
}

impl Availability {
    /// Every status in display order.
    pub const ALL: [Availability; 4] = [
        Availability::Available,
        Availability::Taken,
        Availability::Invalid,
        Availability::Unknown,
    ];

    /// Stable lowercase identifier used in files.
    pub fn as_str(self) -> &'static str {
        match self {
            Availability::Available => "available",
            Availability::Taken => "taken",
            Availability::Invalid => "invalid",
            Availability::Unknown => "unknown",
        }
    }

    /// Parses an identifier produced by [`Availability::as_str`].
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|status| status.as_str() == value)
    }

    /// Name of the text list for this status.
    pub fn file_name(self) -> &'static str {
        match self {
            Availability::Available => "available.txt",
            Availability::Taken => "taken.txt",
            Availability::Invalid => "invalid.txt",
            Availability::Unknown => "unknown.txt",
        }
    }

    /// `true` for results that were read from the page with certainty.
    pub fn is_confirmed(self) -> bool {
        self != Availability::Unknown
    }
}

/// One checked username.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultRecord {
    pub username: String,
    pub status: Availability,
    pub category: String,
    pub score: i32,
    /// Unix timestamp (seconds, UTC) of the check.
    pub checked_at: u64,
    /// How many times the username has been checked.
    pub attempts: u32,
    /// Validation message or reason, as shown by the page.
    pub note: String,
}

/// Number of results per status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub available: usize,
    pub taken: usize,
    pub invalid: usize,
    pub unknown: usize,
}

impl Counts {
    pub fn total(&self) -> usize {
        self.available + self.taken + self.invalid + self.unknown
    }
}

/// Health of the record database.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DbStats {
    /// Distinct usernames stored.
    pub records: usize,
    /// Record lines read from disk.
    pub lines: usize,
    /// Lines that failed the checksum or could not be parsed.
    pub corrupt_lines: usize,
}

/// The data directory: the record database plus the derived text files.
#[derive(Debug)]
pub struct Store {
    root: PathBuf,
    records: BTreeMap<String, ResultRecord>,
    stats: DbStats,
    budget_day: String,
    budget_used: usize,
    db: Option<File>,
}

impl Store {
    /// Opens (and if necessary creates) the data directory at `root`.
    pub fn open(root: &Path) -> Result<Self> {
        fs::create_dir_all(root).map_err(io_error(format!(
            "create data directory {}",
            root.display()
        )))?;
        let db_path = root.join(DB_FILE);
        let mut store = Self {
            root: root.to_path_buf(),
            records: BTreeMap::new(),
            stats: DbStats::default(),
            budget_day: String::new(),
            budget_used: 0,
            db: None,
        };
        store.load()?;
        let mut db = open_append(&db_path)?;
        if db.metadata().map(|meta| meta.len() == 0).unwrap_or(true) {
            writeln!(db, "{DB_HEADER}").map_err(io_error("write results.db header"))?;
            db.sync_data().map_err(io_error("flush results.db"))?;
        }
        store.db = Some(db);
        store.ensure_derived_files()?;
        Ok(store)
    }

    /// The data directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Database health as of the last load or compaction.
    pub fn stats(&self) -> DbStats {
        self.stats
    }

    /// Number of distinct checked usernames.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Latest result for a username.
    pub fn get(&self, username: &str) -> Option<&ResultRecord> {
        self.records.get(&generator::normalize(username))
    }

    /// All results, best ranked first.
    pub fn results_sorted(&self) -> Vec<&ResultRecord> {
        let mut out: Vec<&ResultRecord> = self.records.values().collect();
        out.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.username.cmp(&b.username))
        });
        out
    }

    /// Results with a given status, best ranked first.
    pub fn by_status(&self, status: Availability) -> Vec<&ResultRecord> {
        self.results_sorted()
            .into_iter()
            .filter(|record| record.status == status)
            .collect()
    }

    /// Number of results per status.
    pub fn counts(&self) -> Counts {
        let mut counts = Counts::default();
        for record in self.records.values() {
            match record.status {
                Availability::Available => counts.available += 1,
                Availability::Taken => counts.taken += 1,
                Availability::Invalid => counts.invalid += 1,
                Availability::Unknown => counts.unknown += 1,
            }
        }
        counts
    }

    /// Stores a result durably. Re-checking a username replaces its record
    /// while the previous line stays in the log until the next compaction.
    pub fn record(&mut self, record: ResultRecord) -> Result<()> {
        let line = encode_record(&record);
        self.append(&line)?;
        self.records.insert(record.username.clone(), record);
        self.stats.records = self.records.len();
        Ok(())
    }

    /// Reads the stored candidate queue, keeping its order and dropping
    /// duplicates and malformed lines.
    pub fn load_candidates(&self) -> Result<Vec<String>> {
        let path = self.root.join(CANDIDATES_FILE);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let text =
            fs::read_to_string(&path).map_err(io_error(format!("read {}", path.display())))?;
        let mut seen = BTreeSet::new();
        Ok(text
            .lines()
            .map(str::trim)
            .filter(|line| generator::is_valid_shape(line))
            .filter(|line| seen.insert((*line).to_string()))
            .map(str::to_string)
            .collect())
    }

    /// Loads the candidate queue and scores it.
    pub fn ranked_candidates(&self) -> Result<Vec<Ranked>> {
        let names = self.load_candidates()?;
        Ok(ranking::rank(
            names
                .into_iter()
                .map(|username| generator::Candidate {
                    category: generator::classify(&username),
                    username,
                })
                .collect(),
        ))
    }

    /// Merges `ranked` into the stored queue (previous candidates are kept),
    /// writes it back in ranked order and returns the merged list.
    pub fn save_candidates(&self, ranked: &[Ranked]) -> Result<Vec<Ranked>> {
        let mut merged: BTreeMap<String, Ranked> = BTreeMap::new();
        for name in self.load_candidates()? {
            merged.insert(name.clone(), ranking::rank_one(&name));
        }
        for candidate in ranked {
            merged.insert(candidate.username.clone(), candidate.clone());
        }
        let mut all: Vec<Ranked> = merged.into_values().collect();
        all.sort_by(ranking::compare);

        let names: Vec<&str> = all
            .iter()
            .map(|candidate| candidate.username.as_str())
            .collect();
        export::write_lines(&self.root.join(CANDIDATES_FILE), &names)?;
        Ok(all)
    }

    /// Rewrites the text lists and the CSV export from the database.
    /// Returns the written files with their row counts.
    pub fn export_all(&self) -> Result<Vec<(PathBuf, usize)>> {
        let mut written = Vec::new();
        for status in Availability::ALL {
            let records = self.by_status(status);
            let names: Vec<&str> = records
                .iter()
                .map(|record| record.username.as_str())
                .collect();
            let path = self.root.join(status.file_name());
            let rows = export::write_lines(&path, &names)?;
            written.push((path, rows));
        }
        let all = self.results_sorted();
        let path = self.root.join(CSV_FILE);
        let rows = export::write_csv(&path, &all)?;
        written.push((path, rows));
        Ok(written)
    }

    /// Number of browser checks already performed today (UTC).
    pub fn budget_used_today(&self) -> usize {
        if self.budget_day == today_utc() {
            self.budget_used
        } else {
            0
        }
    }

    /// Records that one browser check was performed.
    pub fn consume_budget(&mut self) -> Result<()> {
        let today = today_utc();
        if self.budget_day != today {
            self.budget_day = today;
            self.budget_used = 0;
        }
        self.budget_used += 1;
        let used = self.budget_used.to_string();
        let line = encode_meta("browser_budget", &[&self.budget_day, &used]);
        self.append(&line)
    }

    /// Rewrites the database with one line per username.
    pub fn vacuum(&mut self) -> Result<()> {
        let path = self.root.join(DB_FILE);
        let tmp = path.with_extension("db.tmp");
        let budget = self.budget_line();
        {
            let mut file =
                File::create(&tmp).map_err(io_error(format!("create {}", tmp.display())))?;
            writeln!(file, "{DB_HEADER}").map_err(io_error(format!("write {}", tmp.display())))?;
            for record in self.records.values() {
                writeln!(file, "{}", encode_record(record))
                    .map_err(io_error(format!("write {}", tmp.display())))?;
            }
            if let Some(line) = &budget {
                writeln!(file, "{line}").map_err(io_error(format!("write {}", tmp.display())))?;
            }
            file.sync_all()
                .map_err(io_error(format!("flush {}", tmp.display())))?;
        }
        // Close the append handle first: Windows refuses to replace open files.
        self.db = None;
        fs::rename(&tmp, &path).map_err(io_error(format!("replace {}", path.display())))?;
        self.db = Some(open_append(&path)?);
        self.stats = DbStats {
            records: self.records.len(),
            lines: self.records.len() + usize::from(budget.is_some()),
            corrupt_lines: 0,
        };
        Ok(())
    }

    fn budget_line(&self) -> Option<String> {
        if self.budget_day.is_empty() {
            None
        } else {
            let used = self.budget_used.to_string();
            Some(encode_meta("browser_budget", &[&self.budget_day, &used]))
        }
    }

    fn load(&mut self) -> Result<()> {
        let path = self.root.join(DB_FILE);
        if !path.exists() {
            return Ok(());
        }
        let file = File::open(&path).map_err(io_error(format!("open {}", path.display())))?;
        let mut lines = BufReader::new(file).lines();
        let header = match lines.next() {
            Some(Ok(line)) => line,
            Some(Err(err)) => return Err(io_error(format!("read {}", path.display()))(err)),
            None => return Ok(()),
        };
        if header.trim_end_matches('\r') != DB_HEADER {
            return Err(Error::Data(format!(
                "{} is not a puh-username-finder database (unexpected header)",
                path.display()
            )));
        }
        for line in lines {
            let line = line.map_err(io_error(format!("read {}", path.display())))?;
            self.stats.lines += 1;
            match decode_line(&line) {
                Ok(Entry::Result(record)) => {
                    self.records.insert(record.username.clone(), record);
                }
                Ok(Entry::Meta { key, values }) => self.apply_meta(&key, &values),
                Err(_) => self.stats.corrupt_lines += 1,
            }
        }
        self.stats.records = self.records.len();
        if self.stats.lines > self.records.len() * 2 + 512 {
            self.vacuum()?;
        }
        Ok(())
    }

    fn apply_meta(&mut self, key: &str, values: &[String]) {
        if key == "browser_budget" && values.len() == 2 {
            if let Ok(used) = values[1].parse::<usize>() {
                self.budget_day = values[0].clone();
                self.budget_used = used;
            }
        }
    }

    fn append(&mut self, line: &str) -> Result<()> {
        let db = self
            .db
            .as_mut()
            .ok_or_else(|| Error::Data("results.db is not open for writing".to_string()))?;
        writeln!(db, "{line}").map_err(io_error("append to results.db"))?;
        db.sync_data().map_err(io_error("flush results.db"))?;
        self.stats.lines += 1;
        Ok(())
    }

    fn ensure_derived_files(&self) -> Result<()> {
        let mut names: Vec<&str> = Availability::ALL
            .iter()
            .map(|status| status.file_name())
            .collect();
        names.push(CANDIDATES_FILE);
        for name in names {
            let path = self.root.join(name);
            OpenOptions::new()
                .append(true)
                .create(true)
                .open(&path)
                .map_err(io_error(format!("create {}", path.display())))?;
        }
        let csv = self.root.join(CSV_FILE);
        let empty = fs::metadata(&csv)
            .map(|meta| meta.len() == 0)
            .unwrap_or(true);
        if empty {
            export::atomic_write(&csv, format!("{}\r\n", export::CSV_HEADER).as_bytes())?;
        }
        Ok(())
    }
}

fn open_append(path: &Path) -> Result<File> {
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .map_err(io_error(format!("open {}", path.display())))
}

#[derive(Debug)]
enum Entry {
    Result(ResultRecord),
    Meta { key: String, values: Vec<String> },
}

fn encode_record(record: &ResultRecord) -> String {
    let body = format!(
        "R\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        percent_encode(&record.username),
        record.status.as_str(),
        percent_encode(&record.category),
        record.score,
        record.checked_at,
        record.attempts,
        percent_encode(&record.note),
    );
    format!("{:08x}\t{}", crc32(body.as_bytes()), body)
}

fn encode_meta(key: &str, values: &[&str]) -> String {
    let mut body = format!("M\t{}", percent_encode(key));
    for value in values {
        body.push('\t');
        body.push_str(&percent_encode(value));
    }
    format!("{:08x}\t{}", crc32(body.as_bytes()), body)
}

fn decode_line(line: &str) -> std::result::Result<Entry, String> {
    let line = line.trim_end_matches('\r');
    let (checksum, body) = line.split_once('\t').ok_or("missing checksum")?;
    let expected = u32::from_str_radix(checksum, 16).map_err(|_| "bad checksum field")?;
    if crc32(body.as_bytes()) != expected {
        return Err("checksum mismatch".to_string());
    }
    let fields: Vec<&str> = body.split('\t').collect();
    match fields.first().copied() {
        Some("R") => {
            if fields.len() != 8 {
                return Err("wrong number of fields".to_string());
            }
            Ok(Entry::Result(ResultRecord {
                username: percent_decode(fields[1]).ok_or("bad username")?,
                status: Availability::parse(fields[2]).ok_or("bad status")?,
                category: percent_decode(fields[3]).ok_or("bad category")?,
                score: fields[4].parse().map_err(|_| "bad score")?,
                checked_at: fields[5].parse().map_err(|_| "bad timestamp")?,
                attempts: fields[6].parse().map_err(|_| "bad attempts")?,
                note: percent_decode(fields[7]).ok_or("bad note")?,
            }))
        }
        Some("M") => {
            if fields.len() < 3 {
                return Err("wrong number of fields".to_string());
            }
            let key = percent_decode(fields[1]).ok_or("bad key")?;
            let mut values = Vec::new();
            for field in &fields[2..] {
                values.push(percent_decode(field).ok_or("bad value")?);
            }
            Ok(Entry::Meta { key, values })
        }
        _ => Err("unknown record kind".to_string()),
    }
}

const fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 != 0 {
                (value >> 1) ^ 0xEDB8_8320
            } else {
                value >> 1
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
}

const CRC_TABLE: [u32; 256] = crc_table();

/// CRC-32 (IEEE 802.3), the checksum used for database records.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in data {
        let index = ((crc ^ u32::from(*byte)) & 0xFF) as usize;
        crc = (crc >> 8) ^ CRC_TABLE[index];
    }
    !crc
}

/// Percent-encodes everything outside the unreserved URI character set, which
/// guarantees the result contains no tabs, line breaks or spaces.
pub fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let unreserved = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            );
        if unreserved {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

/// Reverses [`percent_encode`]. Returns `None` for malformed input.
pub fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 3 > bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Current Unix timestamp in seconds.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// Converts a Unix timestamp to a calendar date in UTC.
pub fn unix_to_ymd(secs: u64) -> (i64, u32, u32) {
    let days = (secs / 86_400) as i64;
    // Howard Hinnant's `civil_from_days` algorithm.
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = (shifted - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_part + 2) / 5 + 1) as u32;
    let month = if month_part < 10 {
        month_part + 3
    } else {
        month_part - 9
    } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// Formats a Unix timestamp as RFC 3339 in UTC, e.g. `2026-12-03T08:15:42Z`.
pub fn unix_to_rfc3339(secs: u64) -> String {
    let (year, month, day) = unix_to_ymd(secs);
    let rem = secs % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

/// Today's's date in UTC as `YYYY-MM-DD`.
pub fn today_utc() -> String {
    let (year, month, day) = unix_to_ymd(now_unix());
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
pub mod test_support {
    use std::fs;
    use std::path::PathBuf;

    /// Creates an empty, unique directory for a test.
    pub fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("puh-username-finder-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::temp_dir;
    use super::*;

    fn record(username: &str, status: Availability, score: i32) -> ResultRecord {
        ResultRecord {
            username: username.to_string(),
            status,
            category: "word".to_string(),
            score,
            checked_at: 1_700_000_000,
            attempts: 1,
            note: String::new(),
        }
    }

    #[test]
    fn open_creates_every_data_file() {
        let dir = temp_dir("store-open");
        let store = Store::open(&dir.join("data")).unwrap();
        for name in [
            CANDIDATES_FILE,
            "available.txt",
            "taken.txt",
            "invalid.txt",
            "unknown.txt",
            CSV_FILE,
            DB_FILE,
        ] {
            assert!(store.root().join(name).exists(), "missing {name}");
        }
        assert_eq!(
            fs::read_to_string(store.root().join(CSV_FILE)).unwrap(),
            format!("{}\r\n", export::CSV_HEADER)
        );
        assert!(store.is_empty());
    }

    #[test]
    fn results_survive_a_restart() {
        let dir = temp_dir("store-restart");
        {
            let mut store = Store::open(&dir).unwrap();
            store
                .record(record("vex", Availability::Available, 70))
                .unwrap();
            store.record(record("ox", Availability::Taken, 80)).unwrap();
        }
        let store = Store::open(&dir).unwrap();
        assert_eq!(store.len(), 2);
        assert_eq!(store.get("vex").unwrap().status, Availability::Available);
        assert_eq!(store.get(" OX ").unwrap().status, Availability::Taken);
        let counts = store.counts();
        assert_eq!(counts.available, 1);
        assert_eq!(counts.taken, 1);
        assert_eq!(counts.total(), 2);
    }

    #[test]
    fn rechecks_replace_the_previous_result() {
        let dir = temp_dir("store-recheck");
        let mut store = Store::open(&dir).unwrap();
        store
            .record(record("vex", Availability::Unknown, 70))
            .unwrap();
        let mut second = record("vex", Availability::Available, 70);
        second.attempts = 2;
        second.note = "Available".to_string();
        store.record(second).unwrap();
        assert_eq!(store.len(), 1);
        let stored = store.get("vex").unwrap();
        assert_eq!(stored.status, Availability::Available);
        assert_eq!(stored.attempts, 2);
        assert_eq!(stored.note, "Available");

        drop(store);
        let store = Store::open(&dir).unwrap();
        assert_eq!(store.get("vex").unwrap().attempts, 2);
        assert_eq!(store.stats().lines, 2);
    }

    #[test]
    fn damaged_lines_are_skipped_and_counted() {
        let dir = temp_dir("store-corrupt");
        {
            let mut store = Store::open(&dir).unwrap();
            store
                .record(record("vex", Availability::Available, 70))
                .unwrap();
        }
        let path = dir.join(DB_FILE);
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str("deadbeef\tR\tbroken\tavailable\tword\t1\t1\t1\t\n");
        text.push_str("not a record at all\n");
        fs::write(&path, text).unwrap();

        let store = Store::open(&dir).unwrap();
        assert_eq!(store.len(), 1);
        assert_eq!(store.stats().corrupt_lines, 2);
        assert_eq!(store.get("vex").unwrap().status, Availability::Available);
    }

    #[test]
    fn a_foreign_database_is_rejected() {
        let dir = temp_dir("store-foreign");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(DB_FILE), "SQLite format 3\0").unwrap();
        assert!(matches!(Store::open(&dir), Err(Error::Data(_))));
    }

    #[test]
    fn vacuum_compacts_the_log() {
        let dir = temp_dir("store-vacuum");
        let mut store = Store::open(&dir).unwrap();
        for round in 0..5 {
            let mut rec = record("vex", Availability::Unknown, 70);
            rec.attempts = round + 1;
            store.record(rec).unwrap();
        }
        store
            .record(record("lux", Availability::Taken, 69))
            .unwrap();
        assert_eq!(store.stats().lines, 6);
        store.vacuum().unwrap();
        assert_eq!(store.stats().lines, 2);
        assert_eq!(store.stats().records, 2);
        assert_eq!(store.get("vex").unwrap().attempts, 5);

        // The compacted file still loads and can be appended to.
        store
            .record(record("neo", Availability::Available, 70))
            .unwrap();
        drop(store);
        let store = Store::open(&dir).unwrap();
        assert_eq!(store.len(), 3);
        assert_eq!(store.stats().corrupt_lines, 0);
    }

    #[test]
    fn notes_with_tabs_and_newlines_round_trip() {
        let dir = temp_dir("store-notes");
        let mut rec = record("vex", Availability::Available, 70);
        rec.note = "line one\twith tab\nline two \"quoted\", 100% ✓".to_string();
        {
            let mut store = Store::open(&dir).unwrap();
            store.record(rec.clone()).unwrap();
        }
        let store = Store::open(&dir).unwrap();
        assert_eq!(store.get("vex").unwrap().note, rec.note);
    }

    #[test]
    fn candidates_are_merged_ranked_and_deduplicated() {
        let dir = temp_dir("store-candidates");
        let store = Store::open(&dir).unwrap();
        let first = vec![ranking::rank_one("vex"), ranking::rank_one("ox")];
        let merged = store.save_candidates(&first).unwrap();
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].username, "ox", "higher score must come first");

        // A later run adds one candidate and repeats another.
        let second = vec![ranking::rank_one("a"), ranking::rank_one("vex")];
        let merged = store.save_candidates(&second).unwrap();
        let names: Vec<&str> = merged.iter().map(|c| c.username.as_str()).collect();
        assert_eq!(names, ["a", "ox", "vex"]);
        assert_eq!(store.load_candidates().unwrap(), ["a", "ox", "vex"]);
    }

    #[test]
    fn malformed_candidate_lines_are_ignored() {
        let dir = temp_dir("store-candidates-bad");
        let store = Store::open(&dir).unwrap();
        fs::write(
            dir.join(CANDIDATES_FILE),
            "vex\n\n  lux  \nTOOLONGNAME\nvex\nbad name\n",
        )
        .unwrap();
        assert_eq!(store.load_candidates().unwrap(), ["vex", "lux"]);
        let ranked = store.ranked_candidates().unwrap();
        assert_eq!(ranked.len(), 2);
        assert!(ranked[0].score >= ranked[1].score);
    }

    #[test]
    fn export_writes_lists_and_csv_in_rank_order() {
        let dir = temp_dir("store-export");
        let mut store = Store::open(&dir).unwrap();
        store
            .record(record("vex", Availability::Available, 70))
            .unwrap();
        store
            .record(record("lux", Availability::Available, 90))
            .unwrap();
        store.record(record("ox", Availability::Taken, 80)).unwrap();
        let written = store.export_all().unwrap();
        assert_eq!(written.len(), 5);

        assert_eq!(
            fs::read_to_string(dir.join("available.txt")).unwrap(),
            "lux\nvex\n"
        );
        assert_eq!(fs::read_to_string(dir.join("taken.txt")).unwrap(), "ox\n");
        assert_eq!(fs::read_to_string(dir.join("invalid.txt")).unwrap(), "");
        assert_eq!(fs::read_to_string(dir.join("unknown.txt")).unwrap(), "");

        let csv = fs::read_to_string(dir.join(CSV_FILE)).unwrap();
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], export::CSV_HEADER);
        assert!(lines[1].starts_with("lux,available,"));
        assert!(lines[2].starts_with("ox,taken,"));
        assert!(lines[3].starts_with("vex,available,"));
        assert_eq!(lines.len(), 4);
    }

    #[test]
    fn lists_are_rewritten_from_the_database() {
        let dir = temp_dir("store-rewrite");
        let mut store = Store::open(&dir).unwrap();
        store
            .record(record("vex", Availability::Available, 70))
            .unwrap();
        store.export_all().unwrap();
        // Simulate an external edit that must not survive the next export.
        fs::write(dir.join("available.txt"), "stale\n").unwrap();
        store.export_all().unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("available.txt")).unwrap(),
            "vex\n"
        );
    }

    #[test]
    fn daily_budget_counts_and_persists() {
        let dir = temp_dir("store-budget");
        {
            let mut store = Store::open(&dir).unwrap();
            assert_eq!(store.budget_used_today(), 0);
            store.consume_budget().unwrap();
            store.consume_budget().unwrap();
            assert_eq!(store.budget_used_today(), 2);
        }
        let store = Store::open(&dir).unwrap();
        assert_eq!(store.budget_used_today(), 2);
    }

    #[test]
    fn budget_from_another_day_is_ignored() {
        let dir = temp_dir("store-budget-day");
        let mut store = Store::open(&dir).unwrap();
        store.apply_meta(
            "browser_budget",
            &["1999-01-01".to_string(), "99".to_string()],
        );
        assert_eq!(store.budget_used_today(), 0);
        store.consume_budget().unwrap();
        assert_eq!(store.budget_used_today(), 1);
    }

    #[test]
    fn crc32_matches_the_reference_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
        assert_ne!(crc32(b"a"), crc32(b"b"));
    }

    #[test]
    fn percent_coding_round_trips() {
        for value in [
            "plain",
            "with space",
            "tab\there",
            "new\nline",
            "100% ✓ $",
            "",
        ] {
            let encoded = percent_encode(value);
            assert!(
                !encoded.contains(['\t', '\n', ' ']),
                "unsafe encoding: {encoded}"
            );
            assert_eq!(percent_decode(&encoded).as_deref(), Some(value));
        }
        assert_eq!(percent_encode("a b"), "a%20b");
        assert_eq!(percent_encode("ox"), "ox");
        assert_eq!(percent_decode("%41"), Some("A".to_string()));
        assert_eq!(percent_decode("%4"), None);
        assert_eq!(percent_decode("%zz"), None);
        assert_eq!(percent_decode("%FF"), None);
    }

    #[test]
    fn record_lines_round_trip() {
        let rec = record("vex", Availability::Invalid, 70);
        let line = encode_record(&rec);
        match decode_line(&line) {
            Ok(Entry::Result(parsed)) => assert_eq!(parsed, rec),
            other => panic!("unexpected entry: {other:?}"),
        }
        // A single flipped character must invalidate the checksum.
        let damaged = line.replace("vex", "vex ");
        assert!(decode_line(&damaged).is_err());
        // A trailing carriage return (Windows line endings) is tolerated.
        assert!(decode_line(&format!("{line}\r")).is_ok());
    }

    #[test]
    fn timestamps_format_as_rfc3339() {
        assert_eq!(unix_to_rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(unix_to_rfc3339(946_684_800), "2000-01-01T00:00:00Z");
        assert_eq!(unix_to_rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(unix_to_rfc3339(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(unix_to_ymd(1_700_000_000), (2023, 11, 14));
        assert!(today_utc().len() == 10);
    }
}
