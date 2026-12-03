//! Tests of the command-line interface, run against the real binary.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use puh_username_finder::export::CSV_HEADER;

fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("puh-username-finder-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// Runs the binary against `dir`, with a Node.js name that cannot start so
/// that no test ever opens a browser.
fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_puh-username-finder"))
        .arg("--data-dir")
        .arg(dir)
        .args(args)
        .env("PUH_NODE", "puh-username-finder-no-such-node")
        .output()
        .expect("run puh-username-finder")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn help_lists_every_command_and_exits_successfully() {
    let dir = temp_dir("cli-help");
    let output = run(&dir, &["--help"]);
    assert!(output.status.success());
    let text = stdout(&output);
    for command in [
        "generate",
        "rank",
        "check",
        "available",
        "export",
        "workflow",
    ] {
        assert!(text.contains(command), "help does not mention {command}");
    }
    assert!(text.contains("--data-dir"));
    assert!(
        !dir.join("results.db").exists(),
        "help must not create data files"
    );
}

#[test]
fn version_is_reported() {
    let dir = temp_dir("cli-version");
    let output = run(&dir, &["--version"]);
    assert!(output.status.success());
    assert!(stdout(&output).contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn bad_invocations_are_usage_errors() {
    let dir = temp_dir("cli-usage");
    for (args, needle) in [
        (vec!["frobnicate"], "unknown command"),
        (vec!["--limit", "abc"], "whole number"),
        (vec!["--min-len", "5"], "--min-len/--max-len"),
        (
            vec!["--min-len", "3", "--max-len", "2"],
            "--min-len/--max-len",
        ),
        (vec!["--categories", "nope"], "unknown category"),
        (vec!["--limit", "0"], "at least 1"),
        (vec!["--nope"], "unknown option"),
        (vec!["generate", "rank"], "unexpected extra argument"),
        (vec!["--limit"], "needs a value"),
    ] {
        let output = run(&dir, &args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(
            stderr(&output).contains(needle),
            "{args:?}: {}",
            stderr(&output)
        );
        assert!(stdout(&output).is_empty(), "{args:?} printed to stdout");
    }
    assert!(!dir.exists() || fs::read_dir(&dir).unwrap().next().is_none());
}

#[test]
fn generate_rank_export_and_summary_work_without_a_browser() {
    let dir = temp_dir("cli-flow");
    let generated = run(
        &dir,
        &[
            "generate",
            "--limit",
            "200",
            "--min-len",
            "2",
            "--max-len",
            "3",
            "--categories",
            "word,element",
        ],
    );
    assert!(generated.status.success(), "{}", stderr(&generated));
    assert!(stdout(&generated).contains("Generated 200 candidates"));

    let candidates = lines(&dir.join("candidates.txt"));
    assert_eq!(candidates.len(), 200);
    assert!(candidates.iter().all(|name| (2..=3).contains(&name.len())));
    let mut sorted = candidates.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), 200, "candidates.txt contains duplicates");

    let ranked = run(&dir, &["rank", "--limit", "5"]);
    assert!(ranked.status.success(), "{}", stderr(&ranked));
    assert!(stdout(&ranked).contains("Ranked 200 candidates"));
    assert!(stdout(&ranked).contains("word"));
    assert!(stdout(&ranked).contains("element"));
    // Ranking rewrites the file in score order; the set of names is unchanged.
    let mut after = lines(&dir.join("candidates.txt"));
    assert_eq!(after.len(), 200);
    after.sort();
    assert_eq!(after, sorted);

    let exported = run(&dir, &["export"]);
    assert!(exported.status.success(), "{}", stderr(&exported));
    for name in ["available.txt", "taken.txt", "invalid.txt", "unknown.txt"] {
        assert_eq!(
            fs::read_to_string(dir.join(name)).unwrap(),
            "",
            "{name} must be empty"
        );
    }
    assert_eq!(
        fs::read_to_string(dir.join("results.csv")).unwrap(),
        format!("{CSV_HEADER}\r\n")
    );
    assert!(dir.join("results.db").exists());

    let available = run(&dir, &["available"]);
    assert!(available.status.success());
    assert!(stdout(&available).contains("No available usernames"));

    let summary = run(&dir, &["summary"]);
    assert!(summary.status.success());
    let text = stdout(&summary);
    assert!(text.contains("## puh-username-finder summary"));
    assert!(text.contains("Candidates stored: **200**"));
    assert!(text.contains("No availability checks have been performed"));
}

#[test]
fn generating_again_keeps_previous_candidates() {
    let dir = temp_dir("cli-merge");
    assert!(run(
        &dir,
        &[
            "generate",
            "--limit",
            "40",
            "--min-len",
            "2",
            "--max-len",
            "3"
        ]
    )
    .status
    .success());
    let second = run(
        &dir,
        &[
            "generate",
            "--limit",
            "10",
            "--min-len",
            "4",
            "--max-len",
            "4",
        ],
    );
    assert!(second.status.success(), "{}", stderr(&second));
    let candidates = lines(&dir.join("candidates.txt"));
    assert_eq!(
        candidates.len(),
        50,
        "previous candidates must be preserved"
    );
    let mut unique = candidates.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 50);
}

#[test]
fn check_without_a_browser_fails_cleanly_and_records_nothing() {
    let dir = temp_dir("cli-check");
    assert!(run(&dir, &["generate", "--limit", "5"]).status.success());
    let before = lines(&dir.join("candidates.txt"));

    let output = run(&dir, &["check", "--limit", "3", "--yes"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("cannot start Node.js"),
        "unexpected error: {}",
        stderr(&output)
    );
    assert_eq!(lines(&dir.join("candidates.txt")), before);
    assert_eq!(
        fs::read_to_string(dir.join("results.csv")).unwrap(),
        format!("{CSV_HEADER}\r\n"),
        "a failed check must not record results"
    );
    assert_eq!(fs::read_to_string(dir.join("available.txt")).unwrap(), "");
}

#[test]
fn the_menu_offers_exactly_the_seven_actions() {
    let dir = temp_dir("cli-menu");
    // No input: the menu is shown once and the program exits at end of input.
    let output = run(&dir, &[]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    let options: Vec<&str> = text
        .lines()
        .filter_map(|line| {
            line.trim()
                .strip_prefix(|c: char| c.is_ascii_digit())
                .map(|_| line.trim())
        })
        .collect();
    assert_eq!(
        options,
        [
            "1. Generate candidates",
            "2. Rank usernames",
            "3. Browser autofill",
            "4. View available",
            "5. Export results",
            "6. Run complete workflow",
            "7. Exit",
        ]
    );
}

#[test]
fn the_menu_runs_actions_and_exits_on_seven() {
    let dir = temp_dir("cli-menu-run");
    let mut child = Command::new(env!("CARGO_BIN_EXE_puh-username-finder"))
        .arg("--data-dir")
        .arg(&dir)
        .env("PUH_NODE", "puh-username-finder-no-such-node")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start puh-username-finder");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"1\n4\n5\nnonsense\n7\n")
        .expect("write menu input");
    let output = child.wait_with_output().expect("wait for the program");
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("Generated"));
    assert!(text.contains("No available usernames"));
    assert!(text.contains("Exported from"));
    assert!(text.contains("is not one of the options"));
    assert!(text.contains("Goodbye."));
    assert!(dir.join("candidates.txt").exists());
    let expected = puh_username_finder::generator::Generator::default()
        .generate()
        .len();
    assert_eq!(lines(&dir.join("candidates.txt")).len(), expected);
}
