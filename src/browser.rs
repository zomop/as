//! Browser-assisted availability checks.
//!
//! Checking a username means opening the puh.gg signup page in a real
//! browser, typing the candidate into the username field and reading the
//! validation feedback the page shows to a normal visitor. The browser is
//! driven by Playwright through a small Node.js sidecar
//! (`scripts/puh_checker.cjs`); this module owns the policy:
//!
//! * it decides what `AVAILABLE`, `TAKEN`, `INVALID` and `UNKNOWN` mean;
//! * it stores every result as soon as it is known, so an interrupted run
//!   resumes where it stopped;
//! * it paces the checks and enforces a daily budget;
//! * it stops - and never tries to work around the site - when a challenge,
//!   a block or a rate-limit message appears.
//!
//! Nothing here registers an account, submits the signup form, or touches
//! the email, invite-code or password steps.

mod json {
    //! A minimal JSON reader and writer for the sidecar protocol.

    use std::fmt::{self, Write as _};

    const MAX_DEPTH: usize = 64;

    /// A JSON value.
    #[derive(Debug, Clone, PartialEq)]
    pub enum Json {
        Null,
        Bool(bool),
        Number(f64),
        Str(String),
        Array(Vec<Json>),
        Object(Vec<(String, Json)>),
    }

    impl Json {
        /// Builds a string value.
        pub fn string(value: impl Into<String>) -> Json {
            Json::Str(value.into())
        }

        /// Builds an integer value.
        pub fn number(value: u64) -> Json {
            Json::Number(value as f64)
        }

        /// Builds an object from `(key, value)` pairs, preserving their order.
        pub fn object(fields: Vec<(&str, Json)>) -> Json {
            Json::Object(
                fields
                    .into_iter()
                    .map(|(key, value)| (key.to_string(), value))
                    .collect(),
            )
        }

        /// Looks up a member of an object.
        pub fn get(&self, key: &str) -> Option<&Json> {
            match self {
                Json::Object(fields) => fields
                    .iter()
                    .find(|(name, _)| name == key)
                    .map(|(_, value)| value),
                _ => None,
            }
        }

        /// The value as a string, if it is one.
        pub fn as_str(&self) -> Option<&str> {
            match self {
                Json::Str(value) => Some(value),
                _ => None,
            }
        }

        /// The value as a boolean, if it is one.
        pub fn as_bool(&self) -> Option<bool> {
            match self {
                Json::Bool(value) => Some(*value),
                _ => None,
            }
        }

        /// The value as a non-negative integer, if it is one.
        pub fn as_u64(&self) -> Option<u64> {
            match self {
                Json::Number(value)
                    if value.is_finite()
                        && *value >= 0.0
                        && value.fract() == 0.0
                        && *value <= 9_007_199_254_740_991.0 =>
                {
                    Some(*value as u64)
                }
                _ => None,
            }
        }

        /// The value as a slice, if it is an array.
        pub fn as_array(&self) -> Option<&[Json]> {
            match self {
                Json::Array(items) => Some(items),
                _ => None,
            }
        }

        /// Parses a complete JSON document.
        pub fn parse(text: &str) -> Result<Json, String> {
            Parser::new(text).parse()
        }
    }

    impl fmt::Display for Json {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Json::Null => f.write_str("null"),
                Json::Bool(true) => f.write_str("true"),
                Json::Bool(false) => f.write_str("false"),
                Json::Number(value) => {
                    if !value.is_finite() {
                        f.write_str("null")
                    } else if value.fract() == 0.0 && value.abs() < 1e15 {
                        write!(f, "{}", *value as i64)
                    } else {
                        write!(f, "{value}")
                    }
                }
                Json::Str(value) => write_string(f, value),
                Json::Array(items) => {
                    f.write_str("[")?;
                    for (index, item) in items.iter().enumerate() {
                        if index > 0 {
                            f.write_str(",")?;
                        }
                        write!(f, "{item}")?;
                    }
                    f.write_str("]")
                }
                Json::Object(fields) => {
                    f.write_str("{")?;
                    for (index, (key, value)) in fields.iter().enumerate() {
                        if index > 0 {
                            f.write_str(",")?;
                        }
                        write_string(f, key)?;
                        f.write_str(":")?;
                        write!(f, "{value}")?;
                    }
                    f.write_str("}")
                }
            }
        }
    }

    fn write_string(f: &mut fmt::Formatter<'_>, value: &str) -> fmt::Result {
        f.write_str("\"")?;
        for ch in value.chars() {
            match ch {
                '"' => f.write_str("\\\"")?,
                '\\' => f.write_str("\\\\")?,
                '\n' => f.write_str("\\n")?,
                '\r' => f.write_str("\\r")?,
                '\t' => f.write_str("\\t")?,
                '\u{8}' => f.write_str("\\b")?,
                '\u{c}' => f.write_str("\\f")?,
                ch if (ch as u32) < 0x20 => write!(f, "\\u{:04x}", ch as u32)?,
                ch => f.write_char(ch)?,
            }
        }
        f.write_str("\"")
    }

    struct Parser<'a> {
        text: &'a str,
        bytes: &'a [u8],
        pos: usize,
    }

    impl<'a> Parser<'a> {
        fn new(text: &'a str) -> Self {
            Self {
                text,
                bytes: text.as_bytes(),
                pos: 0,
            }
        }

        fn parse(mut self) -> Result<Json, String> {
            let value = self.value(0)?;
            self.whitespace();
            if self.pos != self.bytes.len() {
                return Err(format!("unexpected trailing input at byte {}", self.pos));
            }
            Ok(value)
        }

        fn whitespace(&mut self) {
            while matches!(self.bytes.get(self.pos), Some(b' ' | b'\t' | b'\n' | b'\r')) {
                self.pos += 1;
            }
        }

        fn peek(&self) -> Option<u8> {
            self.bytes.get(self.pos).copied()
        }

        fn bump(&mut self) -> Result<char, String> {
            let ch = self.text[self.pos..]
                .chars()
                .next()
                .ok_or_else(|| "unexpected end of input".to_string())?;
            self.pos += ch.len_utf8();
            Ok(ch)
        }

        fn expect(&mut self, byte: u8) -> Result<(), String> {
            self.whitespace();
            match self.peek() {
                Some(found) if found == byte => {
                    self.pos += 1;
                    Ok(())
                }
                Some(found) => Err(format!(
                    "expected '{}' but found '{}' at byte {}",
                    byte as char, found as char, self.pos
                )),
                None => Err(format!("expected '{}' but reached the end", byte as char)),
            }
        }

        fn literal(&mut self, word: &str, value: Json) -> Result<Json, String> {
            if self.bytes[self.pos..].starts_with(word.as_bytes()) {
                self.pos += word.len();
                Ok(value)
            } else {
                Err(format!("invalid literal at byte {}", self.pos))
            }
        }

        fn value(&mut self, depth: usize) -> Result<Json, String> {
            if depth > MAX_DEPTH {
                return Err("nesting is too deep".to_string());
            }
            self.whitespace();
            match self.peek() {
                Some(b'{') => self.object(depth),
                Some(b'[') => self.array(depth),
                Some(b'"') => {
                    self.pos += 1;
                    self.string().map(Json::Str)
                }
                Some(b't') => self.literal("true", Json::Bool(true)),
                Some(b'f') => self.literal("false", Json::Bool(false)),
                Some(b'n') => self.literal("null", Json::Null),
                Some(b'-' | b'0'..=b'9') => self.number(),
                Some(other) => Err(format!(
                    "unexpected byte '{}' at byte {}",
                    other as char, self.pos
                )),
                None => Err("unexpected end of input".to_string()),
            }
        }

        fn object(&mut self, depth: usize) -> Result<Json, String> {
            self.pos += 1;
            let mut fields = Vec::new();
            self.whitespace();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                return Ok(Json::Object(fields));
            }
            loop {
                self.expect(b'"')?;
                let key = self.string()?;
                self.expect(b':')?;
                let value = self.value(depth + 1)?;
                fields.push((key, value));
                self.whitespace();
                match self.next_byte()? {
                    b',' => continue,
                    b'}' => return Ok(Json::Object(fields)),
                    other => {
                        return Err(format!(
                            "unexpected byte '{}' in object at byte {}",
                            other as char,
                            self.pos - 1
                        ))
                    }
                }
            }
        }

        fn array(&mut self, depth: usize) -> Result<Json, String> {
            self.pos += 1;
            let mut items = Vec::new();
            self.whitespace();
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Ok(Json::Array(items));
            }
            loop {
                items.push(self.value(depth + 1)?);
                self.whitespace();
                match self.next_byte()? {
                    b',' => continue,
                    b']' => return Ok(Json::Array(items)),
                    other => {
                        return Err(format!(
                            "unexpected byte '{}' in array at byte {}",
                            other as char,
                            self.pos - 1
                        ))
                    }
                }
            }
        }

        fn next_byte(&mut self) -> Result<u8, String> {
            let byte = self
                .peek()
                .ok_or_else(|| "unexpected end of input".to_string())?;
            self.pos += 1;
            Ok(byte)
        }

        fn string(&mut self) -> Result<String, String> {
            let mut out = String::new();
            loop {
                match self.bump()? {
                    '"' => return Ok(out),
                    '\\' => match self.bump()? {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{8}'),
                        'f' => out.push('\u{c}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => out.push(self.unicode_escape()?),
                        other => return Err(format!("invalid escape '\\{other}'")),
                    },
                    ch if (ch as u32) < 0x20 => {
                        return Err("control character in string".to_string())
                    }
                    ch => out.push(ch),
                }
            }
        }

        fn hex4(&mut self) -> Result<u32, String> {
            let mut value = 0u32;
            for _ in 0..4 {
                let digit = self
                    .bump()?
                    .to_digit(16)
                    .ok_or_else(|| "invalid \\u escape".to_string())?;
                value = value * 16 + digit;
            }
            Ok(value)
        }

        fn unicode_escape(&mut self) -> Result<char, String> {
            let first = self.hex4()?;
            if (0xD800..0xDC00).contains(&first) {
                if self.peek() != Some(b'\\') {
                    return Err("lone surrogate in \\u escape".to_string());
                }
                self.pos += 1;
                if self.bump()? != 'u' {
                    return Err("invalid surrogate pair".to_string());
                }
                let second = self.hex4()?;
                if !(0xDC00..0xE000).contains(&second) {
                    return Err("invalid surrogate pair".to_string());
                }
                let combined = 0x1_0000 + ((first - 0xD800) << 10) + (second - 0xDC00);
                return char::from_u32(combined).ok_or_else(|| "invalid code point".to_string());
            }
            char::from_u32(first).ok_or_else(|| "invalid code point".to_string())
        }

        fn number(&mut self) -> Result<Json, String> {
            let start = self.pos;
            while matches!(
                self.peek(),
                Some(b'-' | b'+' | b'0'..=b'9' | b'.' | b'e' | b'E')
            ) {
                self.pos += 1;
            }
            let text = &self.text[start..self.pos];
            text.parse::<f64>()
                .map(Json::Number)
                .map_err(|_| format!("invalid number '{text}'"))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn primitives_parse() {
            assert_eq!(Json::parse("null").unwrap(), Json::Null);
            assert_eq!(Json::parse(" true ").unwrap(), Json::Bool(true));
            assert_eq!(Json::parse("false").unwrap(), Json::Bool(false));
            assert_eq!(Json::parse("42").unwrap(), Json::Number(42.0));
            assert_eq!(Json::parse("-1.5e3").unwrap(), Json::Number(-1500.0));
            assert_eq!(Json::parse("\"vex\"").unwrap(), Json::string("vex"));
        }

        #[test]
        fn objects_and_arrays_parse() {
            let value = Json::parse(
                r#"{"id":7,"ok":true,"items":[1,"two",{"three":null}],"empty":{},"none":[]}"#,
            )
            .unwrap();
            assert_eq!(value.get("id").and_then(Json::as_u64), Some(7));
            assert_eq!(value.get("ok").and_then(Json::as_bool), Some(true));
            let items = value.get("items").and_then(Json::as_array).unwrap();
            assert_eq!(items.len(), 3);
            assert_eq!(items[1].as_str(), Some("two"));
            assert_eq!(items[2].get("three"), Some(&Json::Null));
            assert_eq!(value.get("empty"), Some(&Json::Object(Vec::new())));
            assert_eq!(value.get("none"), Some(&Json::Array(Vec::new())));
            assert_eq!(value.get("missing"), None);
            assert_eq!(Json::Null.get("x"), None);
        }

        #[test]
        fn strings_handle_escapes_and_unicode() {
            let value = Json::parse(r#""a\"b\\c\/d\ne\tf\u0041\u00e9\ud83d\ude00""#).unwrap();
            assert_eq!(value.as_str(), Some("a\"b\\c/d\ne\tfAé😀"));
            let literal = Json::parse("\"héllo ✓\"").unwrap();
            assert_eq!(literal.as_str(), Some("héllo ✓"));
        }

        #[test]
        fn malformed_input_is_rejected() {
            for bad in [
                "",
                "{",
                "[1,]",
                "{\"a\" 1}",
                "{\"a\":1,}",
                "tru",
                "nul",
                "\"unterminated",
                "\"bad \\x escape\"",
                "\"line\nbreak\"",
                "\"\\ud800\"",
                "\"\\u00\"",
                "01x",
                "{} extra",
                "-",
            ] {
                assert!(Json::parse(bad).is_err(), "{bad:?} should not parse");
            }
        }

        #[test]
        fn deep_nesting_is_rejected() {
            let deep = "[".repeat(200) + &"]".repeat(200);
            assert!(Json::parse(&deep).is_err());
        }

        #[test]
        fn numbers_convert_only_when_they_are_integers() {
            assert_eq!(Json::Number(7.0).as_u64(), Some(7));
            assert_eq!(Json::Number(7.5).as_u64(), None);
            assert_eq!(Json::Number(-1.0).as_u64(), None);
            assert_eq!(Json::Number(f64::NAN).as_u64(), None);
            assert_eq!(Json::string("7").as_u64(), None);
        }

        #[test]
        fn values_round_trip_through_text() {
            let value = Json::object(vec![
                ("cmd", Json::string("check")),
                ("username", Json::string("a\"b\\c\nd\te\u{1}")),
                ("settleMs", Json::number(2500)),
                ("headless", Json::Bool(false)),
                ("args", Json::Array(vec![Json::string("--x"), Json::Null])),
                (
                    "nested",
                    Json::object(vec![("empty", Json::Object(Vec::new()))]),
                ),
            ]);
            let text = value.to_string();
            assert_eq!(Json::parse(&text).unwrap(), value);
            assert!(text.starts_with("{\"cmd\":\"check\""));
            assert!(!text.contains('\n'));
        }

        #[test]
        fn numbers_are_written_compactly() {
            assert_eq!(Json::Number(42.0).to_string(), "42");
            assert_eq!(Json::Number(-0.0).to_string(), "0");
            assert_eq!(Json::Number(1.5).to_string(), "1.5");
            assert_eq!(Json::Number(f64::INFINITY).to_string(), "null");
        }
    }
}

use std::env;
use std::fmt;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::ranking::Ranked;
use crate::storage::{now_unix, Availability, Counts, ResultRecord, Store};
use crate::Result;

pub use json::Json;

/// The page the checker opens.
pub const DEFAULT_SIGNUP_URL: &str = "https://puh.gg/signup";
/// Pause between two checks.
pub const DEFAULT_DELAY_MS: u64 = 1_500;
/// Extra, per-candidate random-looking pause added to [`DEFAULT_DELAY_MS`].
pub const DEFAULT_JITTER_MS: u64 = 500;
/// How long the sidecar waits for the page to react to one candidate.
pub const DEFAULT_SETTLE_MS: u64 = 2_500;
/// How long one sidecar command may take before the session is considered lost.
pub const DEFAULT_TIMEOUT_MS: u64 = 45_000;
/// How long the sidecar looks for the username field before giving up.
pub const DEFAULT_PREPARE_MS: u64 = 20_000;
/// Checks allowed per UTC day.
pub const DEFAULT_DAILY_BUDGET: usize = 300;
/// How often one candidate is checked before it is left as `UNKNOWN`.
pub const DEFAULT_MAX_ATTEMPTS: u32 = 2;
/// Candidates checked when the user does not choose a number.
pub const DEFAULT_CHECK_LIMIT: usize = 25;
/// How often a broken browser session is rebuilt during one run.
const MAX_REOPENS: usize = 3;

/// Wording that means "this name cannot be used" on its own.
const INVALID_EXPLICIT: &[&str] = &[
    "invalid",
    "not valid",
    "isn't valid",
    "is not valid",
    "not a valid",
    "isn't a valid",
    "not allowed",
    "isn't allowed",
    "is not allowed",
    "not permitted",
    "forbidden",
    "prohibited",
    "too short",
    "too long",
    "reserved",
    "unsupported",
    "not supported",
    "doesn't meet",
    "does not meet",
    "can't be used",
    "cannot be used",
    "can't contain",
    "cannot contain",
    "can't include",
    "cannot include",
    "enter a valid",
    "choose a valid",
    "use a valid",
    "try a valid",
];

/// Wording that states a rule. It only counts as an error when the page
/// presents it as one (error styling or `aria-invalid`).
const INVALID_RULE: &[&str] = &[
    "can only contain",
    "may only contain",
    "must only contain",
    "must contain",
    "must be between",
    "must be at least",
    "must be at most",
    "must start",
    "must end",
    "only letters",
    "only numbers",
    "no spaces",
    "spaces are not",
];

/// Rule statements that must never be read as a verdict.
const HINT_ONLY: &[&str] = &[
    "available characters",
    "characters available",
    "allowed characters",
    "permitted characters",
    "supported characters",
    "you can use",
    "can contain",
    "may contain",
    "must contain",
    "can only contain",
    "may only contain",
    "must only contain",
    "only contain",
    "must be between",
    "must be at least",
    "must be at most",
    "must start",
    "must end",
    "only letters",
    "only numbers",
    "no spaces",
    "spaces are not",
    "letters, numbers",
    "letters and numbers",
];

/// Wording that negates availability.
const TAKEN_NEGATED: &[&str] = &[
    "not available",
    "isn't available",
    "is not available",
    "unavailable",
    "not free",
    "isn't free",
    "is not free",
];

/// Other wording that means the name is already claimed.
const TAKEN_OTHER: &[&str] = &[
    "taken",
    "already",
    "in use",
    "is used",
    "someone else",
    "someone has",
    "somebody",
    "owned by",
    "claimed by",
    "has been claimed",
    "try another",
    "choose another",
    "pick another",
    "another username",
    "different username",
];

/// Wording that negates "taken".
const AVAILABLE_NEGATED: &[&str] = &["not taken", "isn't taken", "is not taken"];

/// Other wording that means the name can be claimed.
const AVAILABLE: &[&str] = &[
    "available",
    "is free",
    "you can claim",
    "can be claimed",
    "ready to claim",
    "yours to claim",
    "good to go",
    "looks good",
    "is yours",
    "congratulations",
    "successfully",
    "✓",
    "✔",
];

/// Why the browser automation could not continue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// The site shows a challenge, a block or a rate-limit message.
    Blocked,
    /// No username field could be found on the page.
    NotFound,
    /// Node.js or Playwright is missing, or the browser cannot start.
    Unavailable,
    /// The sidecar did not answer in time.
    Timeout,
    /// The username field disappeared (the page navigated away).
    LostField,
    /// Something covers the username field, so it cannot be filled.
    FieldBlocked,
    /// The page could not be loaded.
    Navigation,
    /// The sidecar sent something unexpected.
    Protocol,
    /// Anything else.
    Other,
}

impl FailureKind {
    /// Stable lowercase identifier.
    pub fn as_str(self) -> &'static str {
        match self {
            FailureKind::Blocked => "blocked",
            FailureKind::NotFound => "not_found",
            FailureKind::Unavailable => "unavailable",
            FailureKind::Timeout => "timeout",
            FailureKind::LostField => "lost_field",
            FailureKind::FieldBlocked => "field_blocked",
            FailureKind::Navigation => "navigation",
            FailureKind::Protocol => "protocol",
            FailureKind::Other => "other",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "blocked" => FailureKind::Blocked,
            "not_found" => FailureKind::NotFound,
            "unavailable" => FailureKind::Unavailable,
            "timeout" => FailureKind::Timeout,
            "lost_field" => FailureKind::LostField,
            "field_blocked" => FailureKind::FieldBlocked,
            "navigation" => FailureKind::Navigation,
            "protocol" => FailureKind::Protocol,
            _ => FailureKind::Other,
        }
    }

    /// `true` when the candidate can be recorded as `UNKNOWN` and the
    /// session rebuilt.
    fn is_transient(self) -> bool {
        matches!(self, FailureKind::Timeout | FailureKind::LostField)
    }
}

/// A browser automation failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserFailure {
    pub kind: FailureKind,
    pub message: String,
}

impl BrowserFailure {
    fn new(kind: FailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for BrowserFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind.as_str(), self.message)
    }
}

/// How the sidecar should drive the browser.
#[derive(Debug, Clone)]
pub struct BrowserConfig {
    /// Page to open.
    pub url: String,
    /// Run without a visible window.
    pub headless: bool,
    /// Playwright channel (`chrome`, `msedge`, ...); `None` uses the bundled
    /// Chromium.
    pub channel: Option<String>,
    /// Explicit browser binary; overrides the channel.
    pub executable_path: Option<String>,
    /// Extra Chromium command-line arguments.
    pub extra_args: Vec<String>,
    /// Node.js executable.
    pub node: String,
    /// Path of `scripts/puh_checker.cjs`.
    pub script: PathBuf,
    /// Time limit for one sidecar command.
    pub timeout: Duration,
    /// How long to wait for the page to react to one candidate.
    pub settle: Duration,
    /// How long to look for the username field before giving up.
    pub prepare: Duration,
    /// Browser locale.
    pub locale: String,
}

impl BrowserConfig {
    /// Builds a configuration from the environment: `PUH_NODE`,
    /// `PUH_CHECKER_SCRIPT`, `PUH_BROWSER_CHANNEL`, `PUH_BROWSER_EXECUTABLE`
    /// and `PUH_BROWSER_ARGS` (comma separated).
    pub fn discover() -> std::result::Result<Self, BrowserFailure> {
        let non_empty = |name: &str| env::var(name).ok().filter(|value| !value.trim().is_empty());
        Ok(Self {
            url: DEFAULT_SIGNUP_URL.to_string(),
            headless: default_headless(),
            channel: non_empty("PUH_BROWSER_CHANNEL"),
            executable_path: non_empty("PUH_BROWSER_EXECUTABLE"),
            extra_args: non_empty("PUH_BROWSER_ARGS")
                .map(|value| {
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|arg| !arg.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            node: non_empty("PUH_NODE").unwrap_or_else(|| "node".to_string()),
            script: find_script()?,
            timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
            settle: Duration::from_millis(DEFAULT_SETTLE_MS),
            prepare: Duration::from_millis(DEFAULT_PREPARE_MS),
            locale: "en-US".to_string(),
        })
    }
}

/// Headed by default; headless on Linux when there is no display to show a
/// window on.
pub fn default_headless() -> bool {
    if cfg!(target_os = "linux") {
        env::var_os("DISPLAY").is_none() && env::var_os("WAYLAND_DISPLAY").is_none()
    } else {
        false
    }
}

fn find_script() -> std::result::Result<PathBuf, BrowserFailure> {
    if let Some(path) = env::var_os("PUH_CHECKER_SCRIPT").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
        return Err(BrowserFailure::new(
            FailureKind::Unavailable,
            format!(
                "PUH_CHECKER_SCRIPT points to {}, which does not exist",
                path.display()
            ),
        ));
    }

    let mut roots = vec![env::current_dir().unwrap_or_default()];
    if let Ok(exe) = env::current_exe() {
        let mut dir = exe.parent().map(Path::to_path_buf);
        for _ in 0..5 {
            match dir {
                Some(current) => {
                    roots.push(current.clone());
                    dir = current.parent().map(Path::to_path_buf);
                }
                None => break,
            }
        }
    }
    for root in roots {
        let candidate = root.join("scripts").join("puh_checker.cjs");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(BrowserFailure::new(
        FailureKind::Unavailable,
        "cannot find scripts/puh_checker.cjs; run the program from the repository root or set PUH_CHECKER_SCRIPT",
    ))
}

/// One piece of visible text that may describe the current candidate.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EvidenceMessage {
    pub text: String,
    pub role: String,
    /// The element is a live region (`role=alert`, `role=status`,
    /// `aria-live`).
    pub live: bool,
    /// The element sits in the form that contains the username field.
    pub near: bool,
    /// The element is styled or wired as an error message.
    pub error: bool,
    /// The text appeared (or was re-evaluated) for the current candidate.
    pub fresh: bool,
}

/// What the page showed for one candidate.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Evidence {
    /// Value of the username field after filling it.
    pub value: String,
    pub messages: Vec<EvidenceMessage>,
    /// `aria-invalid` of the username field.
    pub aria_invalid: Option<bool>,
    /// Whether the form's continue/claim button is disabled.
    pub submit_disabled: Option<bool>,
    pub submit_text: Option<String>,
    /// Step indicator such as `Step 2 of 5`.
    pub step: Option<String>,
    pub url: String,
    pub title: String,
    /// A request was sent after the candidate was typed.
    pub request_seen: bool,
}

impl Evidence {
    /// Parses the `evidence` object of a sidecar reply.
    pub fn from_json(value: &Json) -> std::result::Result<Self, String> {
        if !matches!(value, Json::Object(_)) {
            return Err("evidence must be an object".to_string());
        }
        let text = |key: &str| value.get(key).and_then(Json::as_str).map(str::to_string);
        let flag = |key: &str| value.get(key).and_then(Json::as_bool);
        let mut evidence = Evidence {
            value: text("value").unwrap_or_default(),
            aria_invalid: flag("ariaInvalid"),
            submit_disabled: flag("submitDisabled"),
            submit_text: text("submitText"),
            step: text("step"),
            url: text("url").unwrap_or_default(),
            title: text("title").unwrap_or_default(),
            request_seen: flag("requestSeen").unwrap_or(false),
            messages: Vec::new(),
        };
        if let Some(items) = value.get("messages").and_then(Json::as_array) {
            for item in items {
                let message = item
                    .get("text")
                    .and_then(Json::as_str)
                    .ok_or_else(|| "message without text".to_string())?;
                evidence.messages.push(EvidenceMessage {
                    text: message.to_string(),
                    role: item
                        .get("role")
                        .and_then(Json::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    live: item.get("live").and_then(Json::as_bool).unwrap_or(false),
                    near: item.get("near").and_then(Json::as_bool).unwrap_or(false),
                    error: item.get("error").and_then(Json::as_bool).unwrap_or(false),
                    fresh: item.get("fresh").and_then(Json::as_bool).unwrap_or(false),
                });
            }
        }
        Ok(evidence)
    }

    /// Messages that belong to the form and were produced for this candidate.
    pub fn relevant_messages(&self) -> Vec<&EvidenceMessage> {
        self.messages
            .iter()
            .filter(|message| message.fresh && (message.near || message.live))
            .collect()
    }
}

/// The outcome of one check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub status: Availability,
    /// The page's own wording (or the reason the outcome is unknown).
    pub note: String,
}

impl Verdict {
    pub fn new(status: Availability, note: impl Into<String>) -> Self {
        Self {
            status,
            note: note.into(),
        }
    }
}

fn contains_any(text: &str, patterns: &[&str]) -> bool {
    patterns.iter().any(|pattern| text.contains(pattern))
}

fn shorten(text: &str, limit: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= limit {
        text
    } else {
        let mut out: String = text.chars().take(limit.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Turns what the page showed into a status.
///
/// The rules are deliberately conservative: a candidate is only reported as
/// `AVAILABLE` when the page says so in words and nothing on the page
/// contradicts it. Everything that cannot be interpreted is `UNKNOWN`.
pub fn classify(username: &str, evidence: &Evidence) -> Verdict {
    let _ = username;
    let relevant = evidence.relevant_messages();
    if relevant.is_empty() {
        let note = if evidence.aria_invalid == Some(true) {
            "the field is marked invalid but the page shows no message"
        } else if evidence.messages.is_empty() {
            "the page shows no validation feedback"
        } else {
            "the page shows no new feedback for this candidate"
        };
        return Verdict::new(Availability::Unknown, note);
    }

    let field_invalid = evidence.aria_invalid == Some(true);
    let mut invalid: Vec<&str> = Vec::new();
    let mut taken: Vec<&str> = Vec::new();
    let mut available: Vec<&str> = Vec::new();
    for message in &relevant {
        let text = message.text.to_lowercase();
        let explicit = contains_any(&text, INVALID_EXPLICIT);
        let rule = contains_any(&text, INVALID_RULE) && (message.error || field_invalid);
        if explicit || rule {
            invalid.push(&message.text);
        } else if contains_any(&text, HINT_ONLY) {
            // A statement of the rules, not a verdict.
        } else if contains_any(&text, TAKEN_NEGATED) {
            taken.push(&message.text);
        } else if contains_any(&text, AVAILABLE_NEGATED) {
            available.push(&message.text);
        } else if contains_any(&text, TAKEN_OTHER) {
            taken.push(&message.text);
        } else if contains_any(&text, AVAILABLE) {
            available.push(&message.text);
        }
    }

    let kinds = [
        !invalid.is_empty(),
        !taken.is_empty(),
        !available.is_empty(),
    ];
    let found = kinds.iter().filter(|present| **present).count();
    if found == 0 {
        let seen = relevant
            .iter()
            .map(|message| shorten(&message.text, 60))
            .collect::<Vec<_>>()
            .join(" | ");
        return Verdict::new(
            Availability::Unknown,
            format!("feedback could not be interpreted: {seen}"),
        );
    }
    if found > 1 {
        let mut parts = Vec::new();
        for (label, messages) in [
            ("invalid", &invalid),
            ("taken", &taken),
            ("available", &available),
        ] {
            if let Some(first) = messages.first() {
                parts.push(format!("{label}: {}", shorten(first, 60)));
            }
        }
        return Verdict::new(
            Availability::Unknown,
            format!("conflicting feedback ({})", parts.join("; ")),
        );
    }

    if let Some(first) = invalid.first() {
        return Verdict::new(Availability::Invalid, shorten(first, 160));
    }
    if let Some(first) = taken.first() {
        return Verdict::new(Availability::Taken, shorten(first, 160));
    }
    let first = available[0];
    if field_invalid || evidence.submit_disabled == Some(true) {
        return Verdict::new(
            Availability::Unknown,
            format!(
                "the page says \"{}\" but still blocks the name",
                shorten(first, 80)
            ),
        );
    }
    Verdict::new(Availability::Available, shorten(first, 160))
}

/// Details about the page the session is working on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionInfo {
    pub url: String,
    pub title: String,
    /// Selector or description of the username field.
    pub field: String,
    pub step: Option<String>,
    /// Browser version reported by Playwright.
    pub browser: Option<String>,
}

/// The browser side of a check run.
pub trait Checker {
    /// Opens the signup page and locates the username field.
    fn open(&mut self, config: &BrowserConfig) -> std::result::Result<SessionInfo, BrowserFailure>;
    /// Fills one candidate and reads the page's reaction.
    fn check(&mut self, username: &str) -> std::result::Result<Verdict, BrowserFailure>;
}

enum Line {
    Out(String),
    Eof,
    Err(io::Error),
}

/// A running sidecar process with a browser session inside it.
pub struct BrowserSession {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<Line>,
    stderr: Arc<Mutex<Vec<String>>>,
    next_id: u64,
    timeout: Duration,
    settle: Duration,
    playwright: Option<String>,
}

impl BrowserSession {
    /// Starts the sidecar and waits until it reports that Playwright loaded.
    pub fn start(config: &BrowserConfig) -> std::result::Result<Self, BrowserFailure> {
        let mut command = Command::new(&config.node);
        command
            .arg(&config.script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("NODE_NO_WARNINGS", "1");
        let mut child = command.spawn().map_err(|err| {
            BrowserFailure::new(
                FailureKind::Unavailable,
                format!(
                    "cannot start Node.js ({}): {err}. Install Node.js 20 or newer, then run setup.bat",
                    config.node
                ),
            )
        })?;

        let stdin = child.stdin.take().ok_or_else(|| {
            BrowserFailure::new(FailureKind::Unavailable, "the sidecar has no stdin")
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            BrowserFailure::new(FailureKind::Unavailable, "the sidecar has no stdout")
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            BrowserFailure::new(FailureKind::Unavailable, "the sidecar has no stderr")
        })?;

        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let message = match line {
                    Ok(text) => Line::Out(text),
                    Err(err) => Line::Err(err),
                };
                if sender.send(message).is_err() {
                    return;
                }
            }
            let _ = sender.send(Line::Eof);
        });

        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&log);
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(|line| line.ok()) {
                if let Ok(mut log) = sink.lock() {
                    if log.len() >= 200 {
                        log.remove(0);
                    }
                    log.push(line);
                }
            }
        });

        let mut session = Self {
            child,
            stdin,
            lines,
            stderr: log,
            next_id: 1,
            timeout: config.timeout,
            settle: config.settle,
            playwright: None,
        };

        match session.lines.recv_timeout(Duration::from_secs(30)) {
            Ok(Line::Out(text)) => {
                let value = Json::parse(&text).map_err(|err| {
                    session.failure(
                        FailureKind::Protocol,
                        format!("the sidecar sent an invalid greeting: {err}"),
                    )
                })?;
                if value.get("ok").and_then(Json::as_bool) != Some(true) {
                    return Err(session.reply_failure(&value));
                }
                session.playwright = value
                    .get("playwright")
                    .and_then(Json::as_str)
                    .map(str::to_string);
                Ok(session)
            }
            Ok(Line::Eof) | Err(_) => Err(session.failure(
                FailureKind::Unavailable,
                "the sidecar exited before it was ready",
            )),
            Ok(Line::Err(err)) => Err(session.failure(
                FailureKind::Unavailable,
                format!("cannot read from the sidecar: {err}"),
            )),
        }
    }

    /// Version of Playwright the sidecar loaded, if it reported one.
    pub fn playwright_version(&self) -> Option<&str> {
        self.playwright.as_deref()
    }

    fn stderr_tail(&self) -> String {
        let log = self
            .stderr
            .lock()
            .map(|lines| lines.join(" | "))
            .unwrap_or_default();
        if log.is_empty() {
            String::new()
        } else {
            format!(" (sidecar output: {})", shorten(&log, 400))
        }
    }

    fn failure(&self, kind: FailureKind, message: impl Into<String>) -> BrowserFailure {
        BrowserFailure::new(kind, format!("{}{}", message.into(), self.stderr_tail()))
    }

    fn reply_failure(&self, reply: &Json) -> BrowserFailure {
        let kind = reply
            .get("kind")
            .and_then(Json::as_str)
            .map(FailureKind::parse)
            .unwrap_or(FailureKind::Other);
        let message = reply
            .get("error")
            .and_then(Json::as_str)
            .unwrap_or("the sidecar reported an error without a message");
        let context = reply
            .get("visibleText")
            .and_then(Json::as_str)
            .map(|text| format!(" Page text: {}", shorten(text, 300)))
            .unwrap_or_default();
        self.failure(kind, format!("{message}{context}"))
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn request(&mut self, mut command: Json) -> std::result::Result<Json, BrowserFailure> {
        let id = self.next_id;
        self.next_id += 1;
        if let Json::Object(fields) = &mut command {
            fields.insert(0, ("id".to_string(), Json::number(id)));
        }
        if let Err(err) = writeln!(self.stdin, "{command}").and_then(|()| self.stdin.flush()) {
            return Err(self.failure(
                FailureKind::Other,
                format!("cannot talk to the sidecar: {err}"),
            ));
        }

        let deadline = Instant::now() + self.timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.kill();
                return Err(
                    self.failure(FailureKind::Timeout, "the sidecar did not answer in time")
                );
            }
            match self.lines.recv_timeout(remaining) {
                Ok(Line::Out(text)) => {
                    let Ok(value) = Json::parse(&text) else {
                        continue; // ignore stray output
                    };
                    if value.get("id").and_then(Json::as_u64) != Some(id) {
                        continue;
                    }
                    return Ok(value);
                }
                Ok(Line::Eof) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(self.failure(FailureKind::Other, "the sidecar exited unexpectedly"))
                }
                Ok(Line::Err(err)) => {
                    return Err(self.failure(
                        FailureKind::Other,
                        format!("cannot read from the sidecar: {err}"),
                    ))
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.kill();
                    return Err(
                        self.failure(FailureKind::Timeout, "the sidecar did not answer in time")
                    );
                }
            }
        }
    }

    fn expect_ok(&self, reply: Json) -> std::result::Result<Json, BrowserFailure> {
        if reply.get("ok").and_then(Json::as_bool) == Some(true) {
            Ok(reply)
        } else {
            Err(self.reply_failure(&reply))
        }
    }
}

impl Checker for BrowserSession {
    fn open(&mut self, config: &BrowserConfig) -> std::result::Result<SessionInfo, BrowserFailure> {
        let mut fields = vec![
            ("cmd", Json::string("open")),
            ("url", Json::string(config.url.clone())),
            ("headless", Json::Bool(config.headless)),
            ("locale", Json::string(config.locale.clone())),
            (
                "timeoutMs",
                Json::number(u64::try_from(config.timeout.as_millis()).unwrap_or(u64::MAX)),
            ),
            (
                "prepareMs",
                Json::number(u64::try_from(config.prepare.as_millis()).unwrap_or(u64::MAX)),
            ),
        ];
        if let Some(channel) = &config.channel {
            fields.push(("channel", Json::string(channel.clone())));
        }
        if let Some(path) = &config.executable_path {
            fields.push(("executablePath", Json::string(path.clone())));
        }
        if !config.extra_args.is_empty() {
            fields.push((
                "args",
                Json::Array(
                    config
                        .extra_args
                        .iter()
                        .map(|arg| Json::string(arg.clone()))
                        .collect(),
                ),
            ));
        }
        let reply = self.request(Json::object(fields))?;
        let reply = self.expect_ok(reply)?;
        let text = |key: &str| {
            reply
                .get(key)
                .and_then(Json::as_str)
                .unwrap_or_default()
                .to_string()
        };
        Ok(SessionInfo {
            url: text("url"),
            title: text("title"),
            field: text("field"),
            step: reply.get("step").and_then(Json::as_str).map(str::to_string),
            browser: reply
                .get("browser")
                .and_then(Json::as_str)
                .map(str::to_string),
        })
    }

    fn check(&mut self, username: &str) -> std::result::Result<Verdict, BrowserFailure> {
        let reply = self.request(Json::object(vec![
            ("cmd", Json::string("check")),
            ("username", Json::string(username)),
            (
                "settleMs",
                Json::number(u64::try_from(self.settle.as_millis()).unwrap_or(u64::MAX)),
            ),
        ]))?;
        let reply = self.expect_ok(reply)?;
        let evidence = reply
            .get("evidence")
            .ok_or_else(|| self.failure(FailureKind::Protocol, "the reply has no evidence"))?;
        let evidence = Evidence::from_json(evidence).map_err(|err| {
            self.failure(FailureKind::Protocol, format!("invalid evidence: {err}"))
        })?;
        Ok(classify(username, &evidence))
    }
}

impl Drop for BrowserSession {
    fn drop(&mut self) {
        let _ = writeln!(
            self.stdin,
            "{}",
            Json::object(vec![("cmd", Json::string("quit"))])
        );
        let _ = self.stdin.flush();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) | Err(_) => return,
                Ok(None) => thread::sleep(Duration::from_millis(50)),
            }
        }
        self.kill();
    }
}

/// Limits and pacing for one check run.
#[derive(Debug, Clone)]
pub struct CheckOptions {
    /// Maximum number of candidates to check.
    pub limit: usize,
    /// Pause between two checks.
    pub delay: Duration,
    /// Extra pause, spread over the candidates.
    pub jitter: Duration,
    /// Checks allowed per UTC day (across runs).
    pub daily_budget: usize,
    /// How often a candidate may be checked before it stays `UNKNOWN`.
    pub max_attempts: u32,
}

impl Default for CheckOptions {
    fn default() -> Self {
        Self {
            limit: DEFAULT_CHECK_LIMIT,
            delay: Duration::from_millis(DEFAULT_DELAY_MS),
            jitter: Duration::from_millis(DEFAULT_JITTER_MS),
            daily_budget: DEFAULT_DAILY_BUDGET,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
        }
    }
}

/// What a check run did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckSummary {
    pub attempted: usize,
    pub available: usize,
    pub taken: usize,
    pub invalid: usize,
    pub unknown: usize,
    /// Candidates that still need a check after this run.
    pub pending: usize,
    /// Why the run ended early, if it did.
    pub stopped: Option<String>,
}

/// One completed check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress<'a> {
    /// 1-based position in this run.
    pub index: usize,
    /// Number of checks planned for this run.
    pub total: usize,
    pub username: &'a str,
    pub category: &'a str,
    pub score: i32,
    pub verdict: &'a Verdict,
    /// Totals stored so far.
    pub counts: Counts,
    /// Checks left in today's budget after this one.
    pub budget_left: usize,
}

/// Something that happened during a check run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event<'a> {
    /// The page is open and the username field was found.
    Opened { info: &'a SessionInfo, total: usize },
    /// One candidate was checked and stored.
    Checked(Progress<'a>),
    /// The run ended early.
    Stopped { reason: &'a str },
}

/// Candidates that still need checking, best ranked first: those without a
/// result and those whose only result is `UNKNOWN` and was attempted fewer
/// than `max_attempts` times.
pub fn pending_candidates(store: &Store, max_attempts: u32) -> Result<Vec<Ranked>> {
    let ranked = store.ranked_candidates()?;
    Ok(ranked
        .into_iter()
        .filter(|candidate| match store.get(&candidate.username) {
            None => true,
            Some(record) => !record.status.is_confirmed() && record.attempts < max_attempts,
        })
        .collect())
}

fn jitter_for(username: &str, jitter: Duration) -> Duration {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in username.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let fraction = hash % 1000;
    jitter.mul_f64(fraction as f64 / 1000.0)
}

fn stop_reason(failure: &BrowserFailure) -> String {
    match failure.kind {
        FailureKind::Blocked => format!(
            "the site is showing a challenge, a block or a rate limit, so the run stopped instead of trying to get around it ({failure})"
        ),
        _ => format!("browser automation stopped ({failure})"),
    }
}

/// Checks pending candidates in rank order, storing every result as soon as
/// it is known.
///
/// The run stops early - leaving the remaining candidates pending - when the
/// limit or the daily budget is reached, or when the browser automation
/// reports something it must not work around.
pub fn run_checks<C: Checker + ?Sized>(
    store: &mut Store,
    checker: &mut C,
    config: &BrowserConfig,
    options: &CheckOptions,
    on_event: &mut dyn FnMut(&Event),
) -> Result<CheckSummary> {
    let queue = pending_candidates(store, options.max_attempts)?;
    let budget_left = options
        .daily_budget
        .saturating_sub(store.budget_used_today());
    let total = queue.len().min(options.limit).min(budget_left);
    let mut summary = CheckSummary {
        pending: queue.len(),
        ..CheckSummary::default()
    };
    if total == 0 {
        summary.stopped = Some(if queue.is_empty() {
            "every candidate already has a confirmed result".to_string()
        } else if budget_left == 0 {
            format!(
                "today's budget of {} checks is used up; run again tomorrow",
                options.daily_budget
            )
        } else {
            "the limit is zero".to_string()
        });
        return Ok(summary);
    }

    let info = match checker.open(config) {
        Ok(info) => info,
        Err(failure) => {
            let reason = stop_reason(&failure);
            on_event(&Event::Stopped { reason: &reason });
            summary.stopped = Some(reason);
            return Ok(summary);
        }
    };
    on_event(&Event::Opened { info: &info, total });

    let mut reopens = 0;
    for (index, candidate) in queue.iter().take(total).enumerate() {
        let previous = store.get(&candidate.username).map(|record| record.attempts);
        let outcome = checker.check(&candidate.username);
        let verdict = match outcome {
            Ok(verdict) => verdict,
            Err(failure) if failure.kind.is_transient() && reopens < MAX_REOPENS => {
                reopens += 1;
                let note = format!(
                    "check failed ({}); it will be retried on the next run",
                    failure
                );
                match checker.open(config) {
                    Ok(reopened) => on_event(&Event::Opened {
                        info: &reopened,
                        total,
                    }),
                    Err(reopen) => {
                        let reason = stop_reason(&reopen);
                        on_event(&Event::Stopped { reason: &reason });
                        summary.stopped = Some(reason);
                        break;
                    }
                }
                Verdict::new(Availability::Unknown, note)
            }
            Err(failure) => {
                let reason = stop_reason(&failure);
                on_event(&Event::Stopped { reason: &reason });
                summary.stopped = Some(reason);
                break;
            }
        };

        store.record(ResultRecord {
            username: candidate.username.clone(),
            status: verdict.status,
            category: candidate.category.as_str().to_string(),
            score: candidate.score,
            checked_at: now_unix(),
            attempts: previous.unwrap_or(0) + 1,
            note: verdict.note.clone(),
        })?;
        store.consume_budget()?;
        summary.attempted += 1;
        match verdict.status {
            Availability::Available => summary.available += 1,
            Availability::Taken => summary.taken += 1,
            Availability::Invalid => summary.invalid += 1,
            Availability::Unknown => summary.unknown += 1,
        }
        let progress = Progress {
            index: index + 1,
            total,
            username: &candidate.username,
            category: candidate.category.as_str(),
            score: candidate.score,
            verdict: &verdict,
            counts: store.counts(),
            budget_left: options
                .daily_budget
                .saturating_sub(store.budget_used_today()),
        };
        on_event(&Event::Checked(progress));

        if index + 1 < total {
            let pause = options.delay + jitter_for(&candidate.username, options.jitter);
            if !pause.is_zero() {
                thread::sleep(pause);
            }
        }
    }

    summary.pending = queue.len().saturating_sub(summary.attempted);
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ranking;

    fn message(text: &str) -> EvidenceMessage {
        EvidenceMessage {
            text: text.to_string(),
            role: "alert".to_string(),
            live: true,
            near: true,
            error: false,
            fresh: true,
        }
    }

    fn evidence(text: &str) -> Evidence {
        Evidence {
            value: "vex".to_string(),
            messages: vec![message(text)],
            ..Evidence::default()
        }
    }

    #[test]
    fn available_wording_is_recognised() {
        for text in [
            "vex is available",
            "This username is available!",
            "Good news, this name is free",
            "That username is not taken",
            "You can claim this username",
            "✓ Available",
            "Congratulations, the name is yours",
        ] {
            let verdict = classify("vex", &evidence(text));
            assert_eq!(verdict.status, Availability::Available, "{text}");
            assert!(verdict
                .note
                .contains(text.split_whitespace().next().unwrap()));
        }
    }

    #[test]
    fn taken_wording_is_recognised() {
        for text in [
            "That username is taken",
            "Sorry, this username is already taken",
            "This username is not available",
            "Username unavailable",
            "This name is already in use",
            "Someone else has this username",
            "Please choose another username",
            "This username isn't free",
        ] {
            assert_eq!(
                classify("vex", &evidence(text)).status,
                Availability::Taken,
                "{text}"
            );
        }
    }

    #[test]
    fn invalid_wording_is_recognised() {
        for text in [
            "Invalid username",
            "That username is not valid",
            "This character is not allowed",
            "Username is too short",
            "This username is reserved",
            "Usernames cannot contain spaces",
            "Unsupported characters",
        ] {
            assert_eq!(
                classify("vex", &evidence(text)).status,
                Availability::Invalid,
                "{text}"
            );
        }
    }

    #[test]
    fn rule_statements_need_error_styling_to_count_as_invalid() {
        let rule = "Usernames can only contain letters, numbers and $ ! . _ -";
        // Shown as a plain hint: not a verdict.
        assert_eq!(
            classify("vex", &evidence(rule)).status,
            Availability::Unknown
        );
        // Presented as an error: invalid.
        let mut styled = evidence(rule);
        styled.messages[0].error = true;
        assert_eq!(classify("vex", &styled).status, Availability::Invalid);
        // The field itself is flagged.
        let mut flagged = evidence(rule);
        flagged.aria_invalid = Some(true);
        assert_eq!(classify("vex", &flagged).status, Availability::Invalid);
    }

    #[test]
    fn character_lists_are_never_read_as_available() {
        let hint = "Available characters: A-Z, 0-9, $ ! . _ -";
        assert_eq!(
            classify("vex", &evidence(hint)).status,
            Availability::Unknown
        );
        let hint = "You can use letters and numbers";
        assert_eq!(
            classify("vex", &evidence(hint)).status,
            Availability::Unknown
        );
    }

    #[test]
    fn nothing_visible_is_unknown() {
        let verdict = classify("vex", &Evidence::default());
        assert_eq!(verdict.status, Availability::Unknown);
        assert!(verdict.note.contains("no validation feedback"));
    }

    #[test]
    fn stale_or_unrelated_text_is_ignored() {
        let mut stale = evidence("This username is available");
        stale.messages[0].fresh = false;
        assert_eq!(classify("vex", &stale).status, Availability::Unknown);

        let mut banner = evidence("This username is available");
        banner.messages[0].near = false;
        banner.messages[0].live = false;
        assert_eq!(classify("vex", &banner).status, Availability::Unknown);
    }

    #[test]
    fn unrecognised_feedback_is_unknown_and_quoted() {
        let verdict = classify("vex", &evidence("Hmm, something happened"));
        assert_eq!(verdict.status, Availability::Unknown);
        assert!(verdict.note.contains("Hmm, something happened"));
    }

    #[test]
    fn conflicting_feedback_is_unknown() {
        let mut both = evidence("This username is available");
        both.messages.push(message("This username is taken"));
        let verdict = classify("vex", &both);
        assert_eq!(verdict.status, Availability::Unknown);
        assert!(verdict.note.contains("conflicting"));
    }

    #[test]
    fn positive_text_cannot_override_a_blocked_form() {
        let mut blocked = evidence("This username is available");
        blocked.submit_disabled = Some(true);
        let verdict = classify("vex", &blocked);
        assert_eq!(verdict.status, Availability::Unknown);
        assert!(verdict.note.contains("still blocks"));

        let mut flagged = evidence("This username is available");
        flagged.aria_invalid = Some(true);
        assert_eq!(classify("vex", &flagged).status, Availability::Unknown);
    }

    #[test]
    fn an_invalid_field_without_a_message_is_unknown() {
        let flagged = Evidence {
            aria_invalid: Some(true),
            ..Evidence::default()
        };
        let verdict = classify("vex", &flagged);
        assert_eq!(verdict.status, Availability::Unknown);
        assert!(verdict.note.contains("marked invalid"));
    }

    #[test]
    fn evidence_is_parsed_from_the_sidecar_reply() {
        let reply = Json::parse(
            r#"{"messages":[{"text":"vex is available","role":"alert","live":true,"near":true,"error":false,"fresh":true}],
                "value":"vex","ariaInvalid":false,"submitDisabled":false,"submitText":"Claim now",
                "step":"Step 2 of 5","url":"https://puh.gg/signup","title":"Sign up","requestSeen":true}"#,
        )
        .unwrap();
        let evidence = Evidence::from_json(&reply).unwrap();
        assert_eq!(evidence.value, "vex");
        assert_eq!(evidence.aria_invalid, Some(false));
        assert_eq!(evidence.submit_disabled, Some(false));
        assert_eq!(evidence.submit_text.as_deref(), Some("Claim now"));
        assert_eq!(evidence.step.as_deref(), Some("Step 2 of 5"));
        assert!(evidence.request_seen);
        assert_eq!(evidence.messages.len(), 1);
        assert!(evidence.messages[0].fresh && evidence.messages[0].near);
        assert_eq!(classify("vex", &evidence).status, Availability::Available);

        assert!(Evidence::from_json(&Json::parse("[]").unwrap()).is_err());
        assert!(Evidence::from_json(&Json::parse(r#"{"messages":[{}]}"#).unwrap()).is_err());
        let empty = Evidence::from_json(&Json::parse("{}").unwrap()).unwrap();
        assert_eq!(empty, Evidence::default());
    }

    #[test]
    fn failure_kinds_round_trip() {
        for kind in [
            FailureKind::Blocked,
            FailureKind::NotFound,
            FailureKind::Unavailable,
            FailureKind::Timeout,
            FailureKind::LostField,
            FailureKind::FieldBlocked,
            FailureKind::Navigation,
            FailureKind::Protocol,
        ] {
            assert_eq!(FailureKind::parse(kind.as_str()), kind);
        }
        assert_eq!(FailureKind::parse("something else"), FailureKind::Other);
        assert!(FailureKind::Timeout.is_transient());
        assert!(FailureKind::LostField.is_transient());
        assert!(!FailureKind::Blocked.is_transient());
    }

    #[test]
    fn script_lookup_reports_a_missing_path() {
        let missing = env::temp_dir().join("puh-username-finder-missing-checker.cjs");
        let _ = std::fs::remove_file(&missing);
        env::set_var("PUH_CHECKER_SCRIPT", &missing);
        let failure = find_script().unwrap_err();
        env::remove_var("PUH_CHECKER_SCRIPT");
        assert_eq!(failure.kind, FailureKind::Unavailable);
        assert!(failure.message.contains("does not exist"));
    }

    #[test]
    fn jitter_is_bounded_and_stable() {
        let jitter = Duration::from_millis(500);
        let first = jitter_for("vex", jitter);
        assert_eq!(first, jitter_for("vex", jitter));
        assert!(first <= jitter);
        assert_eq!(jitter_for("vex", Duration::ZERO), Duration::ZERO);
    }

    struct FakeChecker {
        script: Vec<std::result::Result<Verdict, BrowserFailure>>,
        opens: usize,
        checked: Vec<String>,
        open_error: Option<BrowserFailure>,
    }

    impl FakeChecker {
        fn new(script: Vec<std::result::Result<Verdict, BrowserFailure>>) -> Self {
            Self {
                script,
                opens: 0,
                checked: Vec::new(),
                open_error: None,
            }
        }
    }

    impl Checker for FakeChecker {
        fn open(
            &mut self,
            _config: &BrowserConfig,
        ) -> std::result::Result<SessionInfo, BrowserFailure> {
            self.opens += 1;
            match &self.open_error {
                Some(failure) => Err(failure.clone()),
                None => Ok(SessionInfo {
                    field: "input[name=username]".to_string(),
                    ..SessionInfo::default()
                }),
            }
        }

        fn check(&mut self, username: &str) -> std::result::Result<Verdict, BrowserFailure> {
            self.checked.push(username.to_string());
            if self.script.is_empty() {
                return Ok(Verdict::new(Availability::Unknown, "script exhausted"));
            }
            self.script.remove(0)
        }
    }

    fn config() -> BrowserConfig {
        BrowserConfig {
            url: "about:blank".to_string(),
            headless: true,
            channel: None,
            executable_path: None,
            extra_args: Vec::new(),
            node: "node".to_string(),
            script: PathBuf::from("scripts/puh_checker.cjs"),
            timeout: Duration::from_secs(1),
            settle: Duration::from_millis(10),
            prepare: Duration::from_millis(100),
            locale: "en-US".to_string(),
        }
    }

    fn options(limit: usize) -> CheckOptions {
        CheckOptions {
            limit,
            delay: Duration::ZERO,
            jitter: Duration::ZERO,
            daily_budget: 100,
            max_attempts: 2,
        }
    }

    fn seed(store: &Store, names: &[&str]) {
        let ranked: Vec<Ranked> = names.iter().map(|name| ranking::rank_one(name)).collect();
        store.save_candidates(&ranked).unwrap();
    }

    fn verdict(status: Availability) -> std::result::Result<Verdict, BrowserFailure> {
        Ok(Verdict::new(status, "test"))
    }

    #[test]
    fn checks_run_in_rank_order_and_store_every_result() {
        let dir = crate::storage::test_support::temp_dir("browser-run");
        let mut store = Store::open(&dir).unwrap();
        seed(&store, &["zub", "vex", "ox", "a"]);
        let mut checker = FakeChecker::new(vec![
            verdict(Availability::Taken),
            verdict(Availability::Available),
            verdict(Availability::Invalid),
            verdict(Availability::Available),
        ]);
        let mut seen = Vec::new();
        let summary = run_checks(
            &mut store,
            &mut checker,
            &config(),
            &options(10),
            &mut |event| {
                if let Event::Checked(progress) = event {
                    seen.push((
                        progress.index,
                        progress.username.to_string(),
                        progress.verdict.status,
                    ));
                }
            },
        )
        .unwrap();

        assert_eq!(checker.checked, ["a", "ox", "vex", "zub"]);
        assert_eq!(summary.attempted, 4);
        assert_eq!(summary.available, 2);
        assert_eq!(summary.taken, 1);
        assert_eq!(summary.invalid, 1);
        assert_eq!(summary.pending, 0);
        assert!(summary.stopped.is_none());
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[0], (1, "a".to_string(), Availability::Taken));
        assert_eq!(store.get("ox").unwrap().status, Availability::Available);
        assert_eq!(store.get("ox").unwrap().attempts, 1);
        assert_eq!(store.budget_used_today(), 4);
    }

    #[test]
    fn a_run_resumes_where_it_stopped() {
        let dir = crate::storage::test_support::temp_dir("browser-resume");
        let mut store = Store::open(&dir).unwrap();
        seed(&store, &["zub", "vex", "ox", "a"]);
        let mut first = FakeChecker::new(vec![
            verdict(Availability::Taken),
            verdict(Availability::Available),
        ]);
        let summary =
            run_checks(&mut store, &mut first, &config(), &options(2), &mut |_| {}).unwrap();
        assert_eq!(summary.attempted, 2);
        assert_eq!(summary.pending, 2);
        assert_eq!(first.checked, ["a", "ox"]);

        // A new session only sees the two candidates that are still open.
        let mut second = FakeChecker::new(vec![
            verdict(Availability::Taken),
            verdict(Availability::Taken),
        ]);
        let summary = run_checks(
            &mut store,
            &mut second,
            &config(),
            &options(10),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(second.checked, ["vex", "zub"]);
        assert_eq!(summary.attempted, 2);
        assert_eq!(summary.pending, 0);
    }

    #[test]
    fn unknown_results_are_retried_up_to_the_attempt_limit() {
        let dir = crate::storage::test_support::temp_dir("browser-unknown");
        let mut store = Store::open(&dir).unwrap();
        seed(&store, &["vex"]);
        for attempt in 1..=2 {
            let mut checker = FakeChecker::new(vec![verdict(Availability::Unknown)]);
            let summary = run_checks(
                &mut store,
                &mut checker,
                &config(),
                &options(10),
                &mut |_| {},
            )
            .unwrap();
            assert_eq!(summary.attempted, 1, "attempt {attempt}");
            assert_eq!(store.get("vex").unwrap().attempts, attempt);
        }
        // Third run: the candidate has used up its attempts.
        let mut checker = FakeChecker::new(vec![]);
        let summary = run_checks(
            &mut store,
            &mut checker,
            &config(),
            &options(10),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(summary.attempted, 0);
        assert!(checker.checked.is_empty());
        assert!(summary.stopped.unwrap().contains("confirmed result"));
    }

    #[test]
    fn a_transient_failure_records_unknown_and_reopens_the_page() {
        let dir = crate::storage::test_support::temp_dir("browser-transient");
        let mut store = Store::open(&dir).unwrap();
        seed(&store, &["vex", "ox"]);
        let mut checker = FakeChecker::new(vec![
            Err(BrowserFailure::new(FailureKind::Timeout, "no answer")),
            verdict(Availability::Available),
        ]);
        let summary = run_checks(
            &mut store,
            &mut checker,
            &config(),
            &options(10),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(checker.opens, 2);
        assert_eq!(summary.attempted, 2);
        assert_eq!(summary.unknown, 1);
        assert_eq!(summary.available, 1);
        assert_eq!(store.get("ox").unwrap().status, Availability::Unknown);
        assert!(store.get("ox").unwrap().note.contains("no answer"));
        assert_eq!(store.get("vex").unwrap().status, Availability::Available);
        assert!(summary.stopped.is_none());
    }

    #[test]
    fn a_block_stops_the_run_without_recording_anything() {
        let dir = crate::storage::test_support::temp_dir("browser-blocked");
        let mut store = Store::open(&dir).unwrap();
        seed(&store, &["vex", "ox"]);
        let mut checker = FakeChecker::new(vec![Err(BrowserFailure::new(
            FailureKind::Blocked,
            "challenge shown",
        ))]);
        let summary = run_checks(
            &mut store,
            &mut checker,
            &config(),
            &options(10),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(summary.attempted, 0);
        assert_eq!(summary.pending, 2);
        assert!(store.is_empty());
        assert!(summary.stopped.unwrap().contains("challenge"));
        assert_eq!(checker.opens, 1);
    }

    #[test]
    fn a_page_without_a_username_field_stops_the_run() {
        let dir = crate::storage::test_support::temp_dir("browser-open-error");
        let mut store = Store::open(&dir).unwrap();
        seed(&store, &["vex"]);
        let mut checker = FakeChecker::new(vec![]);
        checker.open_error = Some(BrowserFailure::new(FailureKind::NotFound, "no field"));
        let summary = run_checks(
            &mut store,
            &mut checker,
            &config(),
            &options(10),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(summary.attempted, 0);
        assert!(summary.stopped.unwrap().contains("no field"));
    }

    #[test]
    fn the_daily_budget_caps_the_run() {
        let dir = crate::storage::test_support::temp_dir("browser-budget");
        let mut store = Store::open(&dir).unwrap();
        seed(&store, &["vex", "ox", "a"]);
        let mut limited = options(10);
        limited.daily_budget = 2;
        let mut checker = FakeChecker::new(vec![
            verdict(Availability::Taken),
            verdict(Availability::Taken),
        ]);
        let summary =
            run_checks(&mut store, &mut checker, &config(), &limited, &mut |_| {}).unwrap();
        assert_eq!(summary.attempted, 2);
        assert_eq!(summary.pending, 1);

        // The next run in the same day has nothing left.
        let mut checker = FakeChecker::new(vec![]);
        let summary =
            run_checks(&mut store, &mut checker, &config(), &limited, &mut |_| {}).unwrap();
        assert_eq!(summary.attempted, 0);
        assert!(summary.stopped.unwrap().contains("budget"));
    }

    #[test]
    fn the_limit_bounds_the_run() {
        let dir = crate::storage::test_support::temp_dir("browser-limit");
        let mut store = Store::open(&dir).unwrap();
        seed(&store, &["vex", "ox", "a"]);
        let mut checker = FakeChecker::new(vec![verdict(Availability::Taken)]);
        let summary = run_checks(
            &mut store,
            &mut checker,
            &config(),
            &options(1),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(summary.attempted, 1);
        assert_eq!(summary.pending, 2);

        let mut none = FakeChecker::new(vec![]);
        let summary =
            run_checks(&mut store, &mut none, &config(), &options(0), &mut |_| {}).unwrap();
        assert_eq!(summary.attempted, 0);
        assert!(summary.stopped.unwrap().contains("limit"));
    }
}
