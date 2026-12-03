//! Optional end-to-end test of the browser automation.
//!
//! It drives the real Playwright sidecar against `tests/fixtures/mock_signup.html`,
//! a local test page served from 127.0.0.1 that imitates the visible parts of
//! a signup flow. It never contacts puh.gg and the answers the page gives are
//! made up for testing.
//!
//! The test needs Node.js, Playwright and a Chromium browser, so it only runs
//! when `PUH_E2E=1` is set. Useful environment variables for restricted
//! machines: `PUH_NODE`, `PUH_BROWSER_EXECUTABLE`, `PUH_BROWSER_ARGS`.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use puh_username_finder::browser::{
    self, BrowserConfig, BrowserSession, CheckOptions, Checker, FailureKind,
};
use puh_username_finder::ranking;
use puh_username_finder::storage::{Availability, Store};

const SIGNUP_PAGE: &str = include_str!("fixtures/mock_signup.html");
const BLOCKED_PAGE: &str = "<!doctype html><html><head><title>Just a moment...</title></head>\
<body><h1>Just a moment...</h1><p>Verify you are human to continue.</p></body></html>";
const NO_FIELD_PAGE: &str = "<!doctype html><html><head><title>Sign up</title></head><body>\
<h1>Sign up</h1><p>Enter your invite code to continue.</p>\
<input type=\"text\" name=\"invite_code\" placeholder=\"Invite code\">\
<button type=\"button\">Continue</button></body></html>";

/// A tiny HTTP server for the test page and its fake availability endpoint.
struct MockServer {
    port: u16,
}

static SERVER: OnceLock<MockServer> = OnceLock::new();

fn server() -> &'static MockServer {
    SERVER.get_or_init(MockServer::start)
}

impl MockServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local port");
        let port = listener.local_addr().expect("local address").port();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                thread::spawn(move || handle(stream));
            }
        });
        Self { port }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
}

fn handle(mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Ok(cloned) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(cloned);
    let mut request = String::new();
    if reader.read_line(&mut request).is_err() {
        return;
    }
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) if line == "\r\n" || line == "\n" => break,
            Ok(_) => {}
            Err(_) => return,
        }
    }
    let target = request.split_whitespace().nth(1).unwrap_or("/").to_string();
    let (status, content_type, body) = route(&target);
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Both);
}

fn route(target: &str) -> (&'static str, &'static str, String) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    match path {
        "/" | "/signup" => (
            "200 OK",
            "text/html; charset=utf-8",
            SIGNUP_PAGE.to_string(),
        ),
        "/blocked" => (
            "200 OK",
            "text/html; charset=utf-8",
            BLOCKED_PAGE.to_string(),
        ),
        "/no-field" => (
            "200 OK",
            "text/html; charset=utf-8",
            NO_FIELD_PAGE.to_string(),
        ),
        "/api/username" => {
            let name = query
                .split('&')
                .find_map(|pair| pair.strip_prefix("u="))
                .map(percent_decode)
                .unwrap_or_default();
            thread::sleep(Duration::from_millis(60));
            let status = match name.as_str() {
                "a" | "ox" | "neo" => "taken",
                "$" => "reserved",
                "vex" => "silent",
                _ => "available",
            };
            (
                "200 OK",
                "application/json",
                format!("{{\"status\":\"{status}\"}}"),
            )
        }
        _ => (
            "404 Not Found",
            "text/plain; charset=utf-8",
            "not found".to_string(),
        ),
    }
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        out.push(b'%');
                        index += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn enabled() -> bool {
    std::env::var("PUH_E2E")
        .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn skip() {
    eprintln!(
        "skipped: set PUH_E2E=1 with Node.js and Playwright installed to run the browser test"
    );
}

fn config(path: &str) -> BrowserConfig {
    let mut config = BrowserConfig::discover().expect("scripts/puh_checker.cjs must be found");
    config.url = server().url(path);
    config.headless = true;
    config.timeout = Duration::from_secs(60);
    config.prepare = Duration::from_secs(6);
    config.settle = Duration::from_millis(1500);
    config
}

fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("puh-username-finder-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn visible_feedback_is_classified_end_to_end() {
    if !enabled() {
        skip();
        return;
    }
    let config = config("/signup");
    let mut session = BrowserSession::start(&config).expect("start the sidecar");
    let info = session.open(&config).expect("open the test page");
    assert!(
        info.field.contains("username"),
        "unexpected field: {}",
        info.field
    );
    assert_eq!(info.step.as_deref(), Some("Step 2 of 5"));

    for (name, expected) in [
        ("a", Availability::Taken),
        ("ox", Availability::Taken),
        ("vex", Availability::Unknown),
        ("lux", Availability::Available),
        ("zub", Availability::Available),
        ("$", Availability::Invalid),
        ("neo", Availability::Taken),
        ("bad name", Availability::Invalid),
    ] {
        let verdict = session
            .check(name)
            .unwrap_or_else(|failure| panic!("{name}: {failure}"));
        assert_eq!(verdict.status, expected, "{name}: {verdict:?}");
    }
}

#[test]
fn a_challenge_or_a_missing_field_stops_the_session() {
    if !enabled() {
        skip();
        return;
    }
    let mut session = BrowserSession::start(&config("/blocked")).expect("start the sidecar");

    let blocked = session
        .open(&config("/blocked"))
        .expect_err("a challenge must stop the run");
    assert_eq!(blocked.kind, FailureKind::Blocked);

    let missing = session
        .open(&config("/no-field"))
        .expect_err("a page without a username field must stop the run");
    assert_eq!(missing.kind, FailureKind::NotFound);
}

#[test]
fn a_check_run_stores_every_result_and_resumes() {
    if !enabled() {
        skip();
        return;
    }
    let dir = temp_dir("e2e-run");
    let mut store = Store::open(&dir).expect("open the store");
    let candidates: Vec<_> = ["a", "ox", "vex", "lux"]
        .iter()
        .map(|name| ranking::rank_one(name))
        .collect();
    store.save_candidates(&candidates).expect("seed candidates");

    let config = config("/signup");
    let options = CheckOptions {
        limit: 10,
        delay: Duration::ZERO,
        jitter: Duration::ZERO,
        daily_budget: 100,
        max_attempts: 2,
    };
    let mut session = BrowserSession::start(&config).expect("start the sidecar");
    let summary = browser::run_checks(&mut store, &mut session, &config, &options, &mut |_| {})
        .expect("run the checks");
    assert_eq!(summary.attempted, 4);
    assert_eq!(summary.available, 1);
    assert_eq!(summary.taken, 2);
    assert_eq!(summary.unknown, 1);
    assert!(summary.stopped.is_none());

    store.export_all().expect("export");
    assert_eq!(
        fs::read_to_string(dir.join("available.txt")).unwrap(),
        "lux\n"
    );
    assert_eq!(
        fs::read_to_string(dir.join("taken.txt")).unwrap(),
        "a\nox\n"
    );
    assert_eq!(
        fs::read_to_string(dir.join("unknown.txt")).unwrap(),
        "vex\n"
    );

    // Resume: only the unknown candidate is left, and it gets one more try.
    let summary = browser::run_checks(&mut store, &mut session, &config, &options, &mut |_| {})
        .expect("resume the checks");
    assert_eq!(summary.attempted, 1);
    assert_eq!(summary.unknown, 1);
    assert_eq!(store.get("vex").unwrap().attempts, 2);

    // Third run: nothing is left to check.
    let summary = browser::run_checks(&mut store, &mut session, &config, &options, &mut |_| {})
        .expect("run the checks again");
    assert_eq!(summary.attempted, 0);
    assert!(summary.stopped.is_some());
}
