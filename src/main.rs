//! Terminal front end for puh-username-finder.
//!
//! Without arguments the program shows a seven-item menu. The same actions
//! are available as commands so the tool can be scripted (for example in
//! GitHub Actions, where no browser is used).

use std::collections::BTreeSet;
use std::env;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use puh_username_finder::browser::{
    self, BrowserConfig, BrowserSession, CheckOptions, CheckSummary, Event, DEFAULT_CHECK_LIMIT,
    DEFAULT_DAILY_BUDGET, DEFAULT_DELAY_MS, DEFAULT_JITTER_MS, DEFAULT_MAX_ATTEMPTS,
};
use puh_username_finder::generator::{self, Category, Generator, GeneratorConfig};
use puh_username_finder::ranking::{self, Ranked};
use puh_username_finder::storage::{self, Availability, Store};
use puh_username_finder::{Error, Result};

const USAGE: &str = "\
puh-username-finder - find short puh.gg usernames

Usage:
    puh-username-finder [OPTIONS] [COMMAND]

Commands:
    (none)       Show the interactive menu
    generate     Generate candidates and merge them into data/candidates.txt
    rank         Rank the stored candidates
    check        Open the signup page in a browser and check candidates
    available    Show the available usernames found so far
    export       Write the result lists and results.csv
    workflow     generate, rank, check, show available, export
    summary      Print a Markdown summary of the stored data
    help         Show this help

Options:
    --data-dir <DIR>       Data directory (default: data)
    --limit <N>            Candidates to keep (generate), to check (check,
                           workflow) or to show (rank, available)
    --min-len <N>          Shortest candidate to generate, 1-4 (default: 1)
    --max-len <N>          Longest candidate to generate, 1-4 (default: 4)
    --categories <LIST>    Comma-separated categories to generate
    --headless             Run the browser without a window
    --headed               Run the browser in a visible window (default)
    --channel <NAME>       Browser channel: chromium (default), chrome, msedge
    --delay-ms <MS>        Pause between two checks (default: 1500)
    --daily-budget <N>     Checks allowed per day (default: 300)
    --max-attempts <N>     Checks per candidate before it stays unknown (default: 2)
    --url <URL>            Page to open (default: https://puh.gg/signup)
    -y, --yes              Never ask questions; use the defaults
    -h, --help             Show this help
    -V, --version          Show the version
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Menu,
    Generate,
    Rank,
    Check,
    Available,
    Export,
    Workflow,
    Summary,
    Help,
    Version,
}

#[derive(Debug, Clone)]
struct Options {
    command: Command,
    data_dir: PathBuf,
    limit: Option<usize>,
    min_len: usize,
    max_len: usize,
    categories: Option<BTreeSet<Category>>,
    headless: Option<bool>,
    channel: Option<String>,
    delay_ms: u64,
    daily_budget: usize,
    max_attempts: u32,
    url: Option<String>,
    yes: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            command: Command::Menu,
            data_dir: PathBuf::from("data"),
            limit: None,
            min_len: generator::MIN_LENGTH,
            max_len: generator::MAX_LENGTH,
            categories: None,
            headless: None,
            channel: None,
            delay_ms: DEFAULT_DELAY_MS,
            daily_budget: DEFAULT_DAILY_BUDGET,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            url: None,
            yes: false,
        }
    }
}

fn parse_command(value: &str) -> Option<Command> {
    Some(match value.to_ascii_lowercase().as_str() {
        "menu" => Command::Menu,
        "generate" => Command::Generate,
        "rank" => Command::Rank,
        "check" | "autofill" => Command::Check,
        "available" => Command::Available,
        "export" => Command::Export,
        "workflow" | "all" => Command::Workflow,
        "summary" => Command::Summary,
        "help" => Command::Help,
        "version" => Command::Version,
        _ => return None,
    })
}

fn parse_number<T: std::str::FromStr>(name: &str, value: &str) -> std::result::Result<T, String> {
    value
        .parse::<T>()
        .map_err(|_| format!("{name} expects a whole number, got {value:?}"))
}

fn take_value(
    args: &[String],
    index: &mut usize,
    inline: Option<&str>,
    name: &str,
) -> std::result::Result<String, String> {
    if let Some(value) = inline {
        return Ok(value.to_string());
    }
    let value = args
        .get(*index)
        .cloned()
        .ok_or_else(|| format!("{name} needs a value"))?;
    *index += 1;
    Ok(value)
}

fn parse_args(args: &[String]) -> std::result::Result<Options, String> {
    let mut options = Options::default();
    let mut command: Option<Command> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].clone();
        index += 1;
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value)),
            _ => (arg.as_str(), None),
        };
        match name {
            "--data-dir" => {
                options.data_dir = PathBuf::from(take_value(args, &mut index, inline, name)?);
            }
            "--limit" => {
                options.limit = Some(parse_number(
                    name,
                    &take_value(args, &mut index, inline, name)?,
                )?);
            }
            "--min-len" => {
                options.min_len = parse_number(name, &take_value(args, &mut index, inline, name)?)?;
            }
            "--max-len" => {
                options.max_len = parse_number(name, &take_value(args, &mut index, inline, name)?)?;
            }
            "--categories" => {
                let value = take_value(args, &mut index, inline, name)?;
                let mut set = BTreeSet::new();
                for item in value
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                {
                    let category = Category::parse(item).ok_or_else(|| {
                        format!(
                            "unknown category {item:?}; valid names: {}",
                            Category::ALL
                                .iter()
                                .map(|category| category.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    })?;
                    set.insert(category);
                }
                if set.is_empty() {
                    return Err("--categories needs at least one category".to_string());
                }
                options.categories = Some(set);
            }
            "--headless" => options.headless = Some(true),
            "--headed" => options.headless = Some(false),
            "--channel" => {
                options.channel = Some(take_value(args, &mut index, inline, name)?);
            }
            "--delay-ms" => {
                options.delay_ms =
                    parse_number(name, &take_value(args, &mut index, inline, name)?)?;
            }
            "--daily-budget" => {
                options.daily_budget =
                    parse_number(name, &take_value(args, &mut index, inline, name)?)?;
            }
            "--max-attempts" => {
                options.max_attempts =
                    parse_number(name, &take_value(args, &mut index, inline, name)?)?;
            }
            "--url" => {
                options.url = Some(take_value(args, &mut index, inline, name)?);
            }
            "--yes" | "-y" => options.yes = true,
            "--help" | "-h" => command = Some(Command::Help),
            "--version" | "-V" => command = Some(Command::Version),
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            other => {
                if command.is_some() {
                    return Err(format!("unexpected extra argument {other:?}"));
                }
                command =
                    Some(parse_command(other).ok_or_else(|| format!("unknown command {other:?}"))?);
            }
        }
    }
    options.command = command.unwrap_or(Command::Menu);

    let config = GeneratorConfig {
        min_len: options.min_len,
        max_len: options.max_len,
        ..GeneratorConfig::default()
    };
    config
        .validate()
        .map_err(|message| message.replace("length range", "--min-len/--max-len"))?;
    if options.limit == Some(0) {
        return Err("--limit must be at least 1".to_string());
    }
    if options.delay_ms > 60_000 {
        return Err("--delay-ms must be 60000 or less".to_string());
    }
    if options.daily_budget == 0 {
        return Err("--daily-budget must be at least 1".to_string());
    }
    if options.max_attempts == 0 {
        return Err("--max-attempts must be at least 1".to_string());
    }
    Ok(options)
}

/* ------------------------------------------------------------------ */
/* Output helpers                                                      */
/* ------------------------------------------------------------------ */

fn print_status(store: &Store) {
    let counts = store.counts();
    let candidates = store
        .load_candidates()
        .map(|names| names.len())
        .unwrap_or(0);
    println!("puh-username-finder {}", env!("CARGO_PKG_VERSION"));
    println!("Data directory: {}", store.root().display());
    println!(
        "Candidates: {candidates}   Checked: {} (available {}, taken {}, invalid {}, unknown {})",
        counts.total(),
        counts.available,
        counts.taken,
        counts.invalid,
        counts.unknown
    );
}

fn print_ranked(ranked: &[Ranked], shown: usize) {
    println!(
        "{:>5}  {:<8} {:>5}  {:<13} LENGTH",
        "RANK", "USERNAME", "SCORE", "CATEGORY"
    );
    for (index, candidate) in ranked.iter().take(shown).enumerate() {
        println!(
            "{:>5}  {:<8} {:>5}  {:<13} {}",
            index + 1,
            candidate.username,
            candidate.score,
            candidate.category.as_str(),
            candidate.username.chars().count()
        );
    }
    if ranked.len() > shown {
        println!("... {} more", ranked.len() - shown);
    }
}

fn print_breakdown(ranked: &[Ranked]) {
    let by_category: Vec<String> = Category::ALL
        .iter()
        .filter_map(|category| {
            let count = ranked
                .iter()
                .filter(|item| item.category == *category)
                .count();
            (count > 0).then(|| format!("{} {count}", category.as_str()))
        })
        .collect();
    let by_length: Vec<String> = (generator::MIN_LENGTH..=generator::MAX_LENGTH)
        .filter_map(|length| {
            let count = ranked
                .iter()
                .filter(|item| item.username.chars().count() == length)
                .count();
            (count > 0).then(|| format!("{length} char: {count}"))
        })
        .collect();
    println!("By category: {}", by_category.join(", "));
    println!("By length:   {}", by_length.join(", "));
}

fn print_event(event: &Event) {
    match event {
        Event::Opened { info, total } => {
            println!("Page: {} ({})", info.title, info.url);
            println!("Username field: {}", info.field);
            if let Some(step) = &info.step {
                println!("Step shown: {step}");
            }
            if let Some(version) = &info.browser {
                println!("Browser: {version}");
            }
            println!(
                "Checking {total} candidates. Every result is saved as soon as it is read; press Ctrl+C to stop and resume later."
            );
            let _ = io::stdout().flush();
        }
        Event::Checked(progress) => {
            println!(
                "[{:>3}/{:<3}] {:<8} {:<9} score {:>3}  {}",
                progress.index,
                progress.total,
                progress.username,
                progress.verdict.status.as_str().to_ascii_uppercase(),
                progress.score,
                progress.verdict.note
            );
            let _ = io::stdout().flush();
        }
        Event::Stopped { reason } => {
            println!("Stopped: {reason}");
        }
    }
}

fn print_check_summary(summary: &CheckSummary) {
    println!(
        "Checked {} candidates: {} available, {} taken, {} invalid, {} unknown.",
        summary.attempted, summary.available, summary.taken, summary.invalid, summary.unknown
    );
    if summary.pending > 0 {
        println!("Still waiting for a check: {} candidates.", summary.pending);
    }
    if let Some(reason) = &summary.stopped {
        println!("The run ended early: {reason}");
    }
}

fn read_line() -> Result<Option<String>> {
    let mut line = String::new();
    match io::stdin().read_line(&mut line) {
        Ok(0) => Ok(None),
        Ok(_) => Ok(Some(line.trim().to_string())),
        Err(err) => Err(Error::Io {
            context: "read from the terminal".to_string(),
            source: err,
        }),
    }
}

/// Asks a question and returns the answer, or `default` when the user just
/// presses Enter, when `--yes` was given or when there is no terminal.
fn ask(question: &str, default: &str, options: &Options) -> Result<Option<String>> {
    let interactive = !options.yes && io::stdin().is_terminal();
    if !interactive {
        return Ok(Some(default.to_string()));
    }
    print!("{question}");
    let _ = io::stdout().flush();
    match read_line()? {
        Some(answer) if answer.is_empty() => Ok(Some(default.to_string())),
        Some(answer) => Ok(Some(answer)),
        None => Ok(None),
    }
}

fn ask_limit(options: &Options) -> Result<Option<usize>> {
    let default = options.limit.unwrap_or(DEFAULT_CHECK_LIMIT);
    let answer = ask(
        &format!("How many candidates should be checked? [{default}] "),
        &default.to_string(),
        options,
    )?;
    match answer {
        None => Ok(None),
        Some(text) => match text.parse::<usize>() {
            Ok(0) => {
                println!("The number must be at least 1.");
                Ok(None)
            }
            Ok(limit) => Ok(Some(limit)),
            Err(_) => {
                println!("{text:?} is not a number.");
                Ok(None)
            }
        },
    }
}

/* ------------------------------------------------------------------ */
/* Commands                                                            */
/* ------------------------------------------------------------------ */

fn generator_config(options: &Options) -> GeneratorConfig {
    GeneratorConfig {
        min_len: options.min_len,
        max_len: options.max_len,
        categories: options.categories.clone(),
        ..GeneratorConfig::default()
    }
}

fn cmd_generate(store: &Store, options: &Options) -> Result<()> {
    let generated = Generator::new(generator_config(options)).generate();
    let mut ranked = ranking::rank(generated);
    if let Some(limit) = options.limit {
        ranked.truncate(limit);
    }
    let fresh = ranked.len();
    let merged = store.save_candidates(&ranked)?;
    println!(
        "Generated {fresh} candidates; {} are now stored in {}.",
        merged.len(),
        store.root().join(storage::CANDIDATES_FILE).display()
    );
    print_breakdown(&merged);
    print_ranked(&merged, 15);
    Ok(())
}

fn cmd_rank(store: &Store, options: &Options) -> Result<()> {
    let stored = store.ranked_candidates()?;
    if stored.is_empty() {
        println!("No candidates are stored yet. Run \"Generate candidates\" first.");
        return Ok(());
    }
    // Rewrites the file in rank order (the previous order is preserved in
    // the merge, duplicates are dropped).
    let ranked = store.save_candidates(&stored)?;
    println!("Ranked {} candidates, best first.", ranked.len());
    print_breakdown(&ranked);
    print_ranked(&ranked, options.limit.unwrap_or(25));
    Ok(())
}

fn browser_config(options: &Options) -> Result<BrowserConfig> {
    let mut config =
        BrowserConfig::discover().map_err(|failure| Error::Browser(failure.to_string()))?;
    if let Some(url) = &options.url {
        config.url = url.clone();
    }
    if let Some(headless) = options.headless {
        config.headless = headless;
    }
    if let Some(channel) = &options.channel {
        config.channel = Some(channel.clone());
    }
    Ok(config)
}

fn cmd_check(store: &mut Store, options: &Options, limit: usize) -> Result<()> {
    let pending = browser::pending_candidates(store, options.max_attempts)?;
    if pending.is_empty() {
        println!("Nothing to check: every stored candidate already has a confirmed result.");
        return Ok(());
    }
    let budget_left = options
        .daily_budget
        .saturating_sub(store.budget_used_today());
    println!(
        "{} candidates are waiting for a check; this run will check up to {} (daily budget left: {}).",
        pending.len(),
        limit.min(pending.len()).min(budget_left),
        budget_left
    );

    let config = browser_config(options)?;
    let check_options = CheckOptions {
        limit,
        delay: Duration::from_millis(options.delay_ms),
        jitter: Duration::from_millis(DEFAULT_JITTER_MS),
        daily_budget: options.daily_budget,
        max_attempts: options.max_attempts,
    };
    let mut session =
        BrowserSession::start(&config).map_err(|failure| Error::Browser(failure.to_string()))?;
    if let Some(version) = session.playwright_version() {
        println!("Playwright {version}");
    }
    let summary = browser::run_checks(
        store,
        &mut session,
        &config,
        &check_options,
        &mut print_event,
    )?;
    drop(session);
    print_check_summary(&summary);

    let written = store.export_all()?;
    println!(
        "Results written to {} ({} files).",
        store.root().display(),
        written.len()
    );
    Ok(())
}

fn cmd_available(store: &Store, options: &Options) -> Result<()> {
    let records = store.by_status(Availability::Available);
    if records.is_empty() {
        println!("No available usernames have been recorded yet.");
        println!("Run \"Browser autofill\" to check candidates on the signup page.");
        return Ok(());
    }
    let shown = options.limit.unwrap_or(100).min(records.len());
    println!(
        "{:>5}  {:<8} {:>5}  {:<13} {:<20} PAGE MESSAGE",
        "RANK", "USERNAME", "SCORE", "CATEGORY", "CHECKED (UTC)"
    );
    for (index, record) in records.iter().take(shown).enumerate() {
        println!(
            "{:>5}  {:<8} {:>5}  {:<13} {:<20} {}",
            index + 1,
            record.username,
            record.score,
            record.category,
            storage::unix_to_rfc3339(record.checked_at),
            record.note
        );
    }
    if records.len() > shown {
        println!(
            "... {} more (see {})",
            records.len() - shown,
            store
                .root()
                .join(Availability::Available.file_name())
                .display()
        );
    }
    Ok(())
}

fn cmd_export(store: &Store) -> Result<()> {
    let written = store.export_all()?;
    println!("Exported from {}", store.root().display());
    for (path, rows) in &written {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        println!("  {name:<16} {rows:>6} rows");
    }
    Ok(())
}

fn cmd_summary(store: &Store) -> Result<()> {
    let ranked = store.ranked_candidates()?;
    let counts = store.counts();
    let last_check = store
        .results_sorted()
        .iter()
        .map(|record| record.checked_at)
        .max();
    println!("## puh-username-finder summary");
    println!();
    println!("- Candidates stored: **{}**", ranked.len());
    if !ranked.is_empty() {
        let by_length: Vec<String> = (generator::MIN_LENGTH..=generator::MAX_LENGTH)
            .filter_map(|length| {
                let count = ranked
                    .iter()
                    .filter(|item| item.username.chars().count() == length)
                    .count();
                (count > 0).then(|| format!("{length} characters: {count}"))
            })
            .collect();
        println!("- Lengths: {}", by_length.join(", "));
        let by_category: Vec<String> = Category::ALL
            .iter()
            .filter_map(|category| {
                let count = ranked
                    .iter()
                    .filter(|item| item.category == *category)
                    .count();
                (count > 0).then(|| format!("{}: {count}", category.as_str()))
            })
            .collect();
        println!("- Categories: {}", by_category.join(", "));
    }
    println!(
        "- Results recorded: **{}** (available {}, taken {}, invalid {}, unknown {})",
        counts.total(),
        counts.available,
        counts.taken,
        counts.invalid,
        counts.unknown
    );
    match last_check {
        Some(timestamp) => println!("- Last check: {}", storage::unix_to_rfc3339(timestamp)),
        None => println!("- Last check: never"),
    }
    if !ranked.is_empty() {
        println!();
        println!("### Top candidates");
        println!();
        println!("| Rank | Username | Score | Category |");
        println!("|-----:|----------|------:|----------|");
        for (index, candidate) in ranked.iter().take(20).enumerate() {
            println!(
                "| {} | `{}` | {} | {} |",
                index + 1,
                candidate.username,
                candidate.score,
                candidate.category.as_str()
            );
        }
    }
    println!();
    if counts.total() == 0 {
        println!(
            "> No availability checks have been performed, so the status lists are empty and `results.csv` contains only its header. Run the browser autofill on a machine with a browser to fill them."
        );
    } else {
        println!(
            "> Availability results were read from the signup page's visible validation feedback by the browser automation; nothing was registered or submitted."
        );
    }
    Ok(())
}

fn cmd_workflow(store: &mut Store, options: &Options, limit: usize) -> Result<()> {
    println!("== 1/5 Generate candidates ==");
    cmd_generate(store, options)?;
    println!();
    println!("== 2/5 Rank usernames ==");
    cmd_rank(store, options)?;
    println!();
    println!("== 3/5 Browser autofill ==");
    cmd_check(store, options, limit)?;
    println!();
    println!("== 4/5 View available ==");
    cmd_available(store, options)?;
    println!();
    println!("== 5/5 Export results ==");
    cmd_export(store)
}

fn run_menu(store: &mut Store, options: &Options) -> Result<()> {
    loop {
        println!();
        print_status(store);
        println!();
        println!("  1. Generate candidates");
        println!("  2. Rank usernames");
        println!("  3. Browser autofill");
        println!("  4. View available");
        println!("  5. Export results");
        println!("  6. Run complete workflow");
        println!("  7. Exit");
        println!();
        print!("Select an option [1-7]: ");
        let _ = io::stdout().flush();
        let Some(choice) = read_line()? else {
            println!();
            return Ok(());
        };
        println!();
        match choice.as_str() {
            "1" => cmd_generate(store, options)?,
            "2" => cmd_rank(store, options)?,
            "3" => {
                if let Some(limit) = ask_limit(options)? {
                    cmd_check(store, options, limit)?;
                }
            }
            "4" => cmd_available(store, options)?,
            "5" => cmd_export(store)?,
            "6" => {
                if let Some(limit) = ask_limit(options)? {
                    cmd_workflow(store, options, limit)?;
                }
            }
            "7" => {
                println!("Goodbye.");
                return Ok(());
            }
            "" => {}
            other => println!("{other:?} is not one of the options. Enter a number from 1 to 7."),
        }
    }
}

fn run(options: Options) -> Result<()> {
    match options.command {
        Command::Help => {
            println!("{USAGE}");
            return Ok(());
        }
        Command::Version => {
            println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => {}
    }

    let mut store = Store::open(&options.data_dir)?;
    match options.command {
        Command::Menu => run_menu(&mut store, &options),
        Command::Generate => cmd_generate(&store, &options),
        Command::Rank => cmd_rank(&store, &options),
        Command::Check => {
            let limit = options.limit.unwrap_or(DEFAULT_CHECK_LIMIT);
            cmd_check(&mut store, &options, limit)
        }
        Command::Available => cmd_available(&store, &options),
        Command::Export => cmd_export(&store),
        Command::Workflow => {
            let limit = options.limit.unwrap_or(DEFAULT_CHECK_LIMIT);
            cmd_workflow(&mut store, &options, limit)
        }
        Command::Summary => cmd_summary(&store),
        Command::Help | Command::Version => Ok(()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let options = match parse_args(&args) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
