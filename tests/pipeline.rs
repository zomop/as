//! End-to-end checks of the generate -> rank -> store -> export pipeline.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use puh_username_finder::export::CSV_HEADER;
use puh_username_finder::generator::{self, Category, Generator, GeneratorConfig};
use puh_username_finder::ranking::{self, Ranked};
use puh_username_finder::storage::{self, Availability, ResultRecord, Store};

fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("puh-username-finder-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn record(candidate: &Ranked, status: Availability, attempts: u32) -> ResultRecord {
    ResultRecord {
        username: candidate.username.clone(),
        status,
        category: candidate.category.as_str().to_string(),
        score: candidate.score,
        checked_at: storage::now_unix(),
        attempts,
        note: "recorded by a test".to_string(),
    }
}

#[test]
fn generation_is_deterministic_and_free_of_duplicates() {
    let first = Generator::default().generate();
    let second = Generator::default().generate();
    assert_eq!(first, second, "two runs must produce the same candidates");

    let names: BTreeSet<&str> = first
        .iter()
        .map(|candidate| candidate.username.as_str())
        .collect();
    assert_eq!(names.len(), first.len(), "the pool contains duplicates");
    assert!(first.len() > 5_000, "only {} candidates", first.len());
    for candidate in &first {
        assert!(
            generator::is_valid_shape(&candidate.username),
            "{:?}",
            candidate.username
        );
        assert!(
            !generator::is_blocked(&candidate.username),
            "{:?}",
            candidate.username
        );
    }

    for name in [
        "ox", "ax", "neo", "lux", "vex", "aero", "lord", "rich", "rare", "void", "larp",
    ] {
        assert!(
            names.contains(name),
            "the documented example {name} is missing"
        );
        assert_eq!(
            generator::classify(name),
            Category::Word,
            "{name} should be a word"
        );
    }
}

#[test]
fn length_and_category_filters_are_respected() {
    let mut categories = BTreeSet::new();
    categories.insert(Category::Word);
    categories.insert(Category::Element);
    let config = GeneratorConfig {
        min_len: 2,
        max_len: 3,
        categories: Some(categories),
        ..GeneratorConfig::default()
    };
    config.validate().unwrap();
    let candidates = Generator::new(config).generate();
    assert!(!candidates.is_empty());
    for candidate in &candidates {
        assert!(
            (2..=3).contains(&candidate.username.len()),
            "{:?}",
            candidate.username
        );
        assert!(
            matches!(candidate.category, Category::Word | Category::Element),
            "{:?} is {:?}",
            candidate.username,
            candidate.category
        );
    }

    let invalid = GeneratorConfig {
        min_len: 3,
        max_len: 2,
        ..GeneratorConfig::default()
    };
    assert!(invalid.validate().is_err());
}

#[test]
fn ranking_is_stable_and_prefers_short_meaningful_names() {
    let ranked = ranking::rank(Generator::default().generate());
    assert_eq!(ranked, ranking::rank(Generator::default().generate()));
    assert!(ranked.windows(2).all(|pair| pair[0].score >= pair[1].score));
    assert!(ranked
        .iter()
        .all(|candidate| (0..=100).contains(&candidate.score)));
    assert_eq!(
        ranked[0].username.len(),
        1,
        "a single character should rank first"
    );

    let position = |name: &str| {
        ranked
            .iter()
            .position(|candidate| candidate.username == name)
            .unwrap_or_else(|| panic!("{name} is not ranked"))
    };
    assert!(position("ox") < position("neo"));
    assert!(position("neo") < position("aero"));

    // Every invented name ranks below the three-letter word "lux".
    let best_invented = ranked
        .iter()
        .find(|candidate| candidate.category == Category::Brandable)
        .expect("the pool contains invented names");
    assert!(
        position("lux") < position(&best_invented.username),
        "words must outrank invented names ({})",
        best_invented.username
    );
}

#[test]
fn a_full_run_persists_everything_and_can_be_resumed() {
    let dir = temp_dir("pipeline");
    let mut store = Store::open(&dir).unwrap();
    let ranked = ranking::rank(Generator::default().generate());
    let merged = store.save_candidates(&ranked).unwrap();
    assert_eq!(merged.len(), ranked.len());

    // Record a few results the way the browser automation would.
    let find = |name: &str| {
        merged
            .iter()
            .find(|candidate| candidate.username == name)
            .unwrap_or_else(|| panic!("{name} was not generated"))
            .clone()
    };
    for (name, status) in [
        ("a", Availability::Taken),
        ("ox", Availability::Taken),
        ("vex", Availability::Available),
        ("neo", Availability::Unknown),
    ] {
        store.record(record(&find(name), status, 1)).unwrap();
    }
    let written = store.export_all().unwrap();
    assert_eq!(written.len(), 5);

    // A fresh process sees the same data.
    drop(store);
    let store = Store::open(&dir).unwrap();
    assert_eq!(store.len(), 4);
    let counts = store.counts();
    assert_eq!((counts.available, counts.taken, counts.unknown), (1, 2, 1));
    assert_eq!(store.by_status(Availability::Available)[0].username, "vex");
    assert_eq!(
        fs::read_to_string(dir.join("available.txt")).unwrap(),
        "vex\n"
    );
    assert_eq!(
        fs::read_to_string(dir.join("taken.txt")).unwrap(),
        "a\nox\n"
    );
    assert_eq!(
        fs::read_to_string(dir.join("unknown.txt")).unwrap(),
        "neo\n"
    );
    assert_eq!(fs::read_to_string(dir.join("invalid.txt")).unwrap(), "");

    let csv = fs::read_to_string(dir.join("results.csv")).unwrap();
    assert!(csv.starts_with(&format!("{CSV_HEADER}\r\n")));
    assert_eq!(csv.lines().count(), 5, "header plus four results");
    assert!(csv.lines().any(|line| line.starts_with("vex,available,")));

    // The candidate queue is intact and still in rank order.
    let candidates = store.load_candidates().unwrap();
    assert_eq!(candidates.len(), ranked.len());
    assert_eq!(
        candidates.first().map(String::as_str),
        Some(ranked[0].username.as_str())
    );
    assert_eq!(store.ranked_candidates().unwrap(), ranked);
}

#[test]
fn regenerating_keeps_existing_candidates_and_never_duplicates() {
    let dir = temp_dir("pipeline-merge");
    let store = Store::open(&dir).unwrap();

    let first = ranking::rank(Generator::default().generate());
    store.save_candidates(&first).unwrap();
    assert_eq!(store.load_candidates().unwrap().len(), first.len());

    // A later run with a narrower configuration must not lose anything.
    let config = GeneratorConfig {
        min_len: 4,
        max_len: 4,
        ..GeneratorConfig::default()
    };
    let second = ranking::rank(Generator::new(config).generate());
    let merged = store.save_candidates(&second).unwrap();
    assert_eq!(merged.len(), first.len());
    let names: BTreeSet<&str> = merged
        .iter()
        .map(|candidate| candidate.username.as_str())
        .collect();
    assert_eq!(names.len(), merged.len());
    assert!(merged.windows(2).all(|pair| pair[0].score >= pair[1].score));

    // The file on disk matches the merged list, one name per line.
    let on_disk = fs::read_to_string(dir.join(storage::CANDIDATES_FILE)).unwrap();
    let lines: Vec<&str> = on_disk.lines().collect();
    assert_eq!(lines.len(), merged.len());
    assert_eq!(lines[0], merged[0].username);
}

#[test]
fn results_are_never_lost_when_a_result_is_replaced() {
    let dir = temp_dir("pipeline-replace");
    let mut store = Store::open(&dir).unwrap();
    let candidate = ranking::rank_one("vex");
    store
        .record(record(&candidate, Availability::Unknown, 1))
        .unwrap();
    store
        .record(record(&candidate, Availability::Available, 2))
        .unwrap();
    store.export_all().unwrap();
    assert_eq!(fs::read_to_string(dir.join("unknown.txt")).unwrap(), "");
    assert_eq!(
        fs::read_to_string(dir.join("available.txt")).unwrap(),
        "vex\n"
    );

    drop(store);
    let store = Store::open(&dir).unwrap();
    let stored = store.get("vex").unwrap();
    assert_eq!(stored.status, Availability::Available);
    assert_eq!(stored.attempts, 2);
    assert_eq!(store.len(), 1, "a re-check must not create a second record");
}
