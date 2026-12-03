//! Classification of the signup page's visible feedback, and the sidecar
//! script that collects it.

use std::fs;
use std::path::Path;
use std::process::Command;

use puh_username_finder::browser::{classify, Evidence, EvidenceMessage, Json};
use puh_username_finder::storage::Availability;

/// Builds evidence with one fresh message next to the username field.
fn shown(text: &str) -> Evidence {
    Evidence {
        value: "vex".to_string(),
        messages: vec![EvidenceMessage {
            text: text.to_string(),
            role: "alert".to_string(),
            live: true,
            near: true,
            error: false,
            fresh: true,
        }],
        ..Evidence::default()
    }
}

#[test]
fn available_feedback_is_classified_as_available() {
    for text in [
        "This username is available",
        "vex is available!",
        "Good news - this username is free",
        "This username is not taken",
        "You can claim this username",
        "✓ Username available",
        "Congratulations, this name is yours",
    ] {
        assert_eq!(
            classify("vex", &shown(text)).status,
            Availability::Available,
            "{text:?}"
        );
    }
}

#[test]
fn taken_feedback_is_classified_as_taken() {
    for text in [
        "That username is taken",
        "This username is already taken",
        "Sorry, this username is not available",
        "Username unavailable",
        "This username is already in use",
        "Someone else has claimed this username",
        "Please try another username",
        "This name isn't free",
    ] {
        assert_eq!(
            classify("vex", &shown(text)).status,
            Availability::Taken,
            "{text:?}"
        );
    }
}

#[test]
fn invalid_feedback_is_classified_as_invalid() {
    for text in [
        "Invalid username",
        "That username is not valid",
        "This character is not allowed",
        "Username is too short",
        "This username is reserved",
        "Usernames cannot contain spaces",
        "Unsupported characters in username",
    ] {
        assert_eq!(
            classify("vex", &shown(text)).status,
            Availability::Invalid,
            "{text:?}"
        );
    }
}

#[test]
fn anything_else_is_unknown() {
    // No feedback at all.
    assert_eq!(
        classify("vex", &Evidence::default()).status,
        Availability::Unknown
    );
    // Feedback that says nothing about availability.
    assert_eq!(
        classify("vex", &shown("Loading...")).status,
        Availability::Unknown
    );
    // A statement of the rules, not a verdict.
    assert_eq!(
        classify(
            "vex",
            &shown("Usernames can only contain letters, numbers and $ ! . _ -")
        )
        .status,
        Availability::Unknown
    );
    // Text that was already on the page before this candidate was typed.
    let mut stale = shown("This username is available");
    stale.messages[0].fresh = false;
    assert_eq!(classify("vex", &stale).status, Availability::Unknown);
    // Text far away from the form that is not a live region.
    let mut banner = shown("This username is available");
    banner.messages[0].near = false;
    banner.messages[0].live = false;
    assert_eq!(classify("vex", &banner).status, Availability::Unknown);
}

#[test]
fn a_positive_message_never_overrides_a_blocked_form() {
    let mut disabled = shown("This username is available");
    disabled.submit_disabled = Some(true);
    assert_eq!(classify("vex", &disabled).status, Availability::Unknown);

    let mut flagged = shown("This username is available");
    flagged.aria_invalid = Some(true);
    assert_eq!(classify("vex", &flagged).status, Availability::Unknown);
}

#[test]
fn a_sidecar_reply_is_parsed_and_classified() {
    let reply = Json::parse(
        r##"{"id":4,"ok":true,"username":"vex","evidence":{
             "value":"vex",
             "messages":[{"key":"#message","text":"That username is already taken","role":"alert",
                          "live":true,"near":true,"error":true,"fresh":true}],
             "ariaInvalid":true,"submitDisabled":true,"submitText":"Claim now",
             "step":"Step 2 of 5","url":"https://puh.gg/signup","title":"Sign up","requestSeen":true}}"##,
    )
    .expect("valid JSON");
    let evidence = Evidence::from_json(reply.get("evidence").unwrap()).unwrap();
    let verdict = classify("vex", &evidence);
    assert_eq!(verdict.status, Availability::Taken);
    assert_eq!(verdict.note, "That username is already taken");
}

#[test]
fn the_sidecar_script_is_present_and_never_submits_the_form() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/puh_checker.cjs");
    assert!(script.is_file(), "missing {}", script.display());
    let source = fs::read_to_string(&script).expect("read sidecar script");
    for forbidden in [
        "form.submit",
        "requestSubmit",
        "press('Enter')",
        "press(\"Enter\")",
    ] {
        assert!(
            !source.contains(forbidden),
            "the sidecar must not contain {forbidden:?}"
        );
    }
    for command in ["'open'", "'check'", "'close'", "'quit'"] {
        assert!(
            source.contains(command),
            "the sidecar no longer handles {command}"
        );
    }

    // Syntax-check the script when Node.js is available.
    if Command::new("node").arg("--version").output().is_ok() {
        let status = Command::new("node")
            .arg("--check")
            .arg(&script)
            .status()
            .expect("run node --check");
        assert!(
            status.success(),
            "scripts/puh_checker.cjs has a syntax error"
        );
    }
}
