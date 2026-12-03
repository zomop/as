# puh-username-finder

Find short, meaningful usernames for [puh.gg](https://puh.gg/signup): generate
candidates, rank them, check them in a real browser, and keep the results.

- **Generator** – more than 7,000 candidates of 1–4 characters: dictionary
  words in several languages, initialisms, element symbols, country codes,
  single characters and pronounceable invented names.
- **Ranking** – a deterministic 0–100 score (length, meaning,
  pronounceability, looks, brand fit), so the same candidates always come out
  in the same order.
- **Browser autofill** – opens the signup page with Playwright, finds the
  username field, types one candidate at a time and reads the validation
  feedback that is visible on the page: `AVAILABLE`, `TAKEN`, `INVALID` or
  `UNKNOWN`.
- **Storage** – every result is saved the moment it is read, so an interrupted
  run resumes where it stopped.
- **Export** – `available.txt`, `taken.txt`, `invalid.txt`, `unknown.txt` and
  `results.csv`.

This project is not affiliated with puh.gg. It never creates an account and
never submits the signup form.

## Quick start (Windows)

```powershell
git clone https://github.com/zomop/as.git
cd as
.\setup.bat
.\run.bat
```

`setup.bat` installs anything that is missing (Rust, Node.js 20+, Playwright's
Chromium browser), then builds `target\release\puh-username-finder.exe`.
`run.bat` starts the program; it runs `setup.bat` first if the executable has
not been built.

Requirements: Windows 10 or 11, an internet connection for the setup, and
about 1 GB of free disk space for the toolchains and the browser.

On Linux or macOS the equivalent is:

```sh
npm install && npx playwright install chromium   # browser automation
cargo build --release                            # the program
./target/release/puh-username-finder             # interactive menu
```

## The menu

```
1. Generate candidates
2. Rank usernames
3. Browser autofill
4. View available
5. Export results
6. Run complete workflow
7. Exit
```

Everything is automatic: the program never asks you to type a username or to
decide whether a name is available. Option 6 runs options 1 to 5 in order.

## Commands

Every menu action is also a command, so the program can be scripted:

```sh
puh-username-finder generate --limit 500          # build and store candidates
puh-username-finder rank --limit 25               # show the best candidates
puh-username-finder check --limit 50              # check availability in a browser
puh-username-finder available                     # list the available names
puh-username-finder export                        # write the lists and results.csv
puh-username-finder workflow --limit 50           # generate, rank, check, show, export
puh-username-finder summary                       # Markdown summary of the stored data
```

| Option | Meaning | Default |
|---|---|---|
| `--data-dir <DIR>` | Where the data files live | `data` |
| `--limit <N>` | Candidates to keep (`generate`), to check (`check`, `workflow`) or to show (`rank`, `available`) | all / 25 / 25 / 100 |
| `--min-len <N>`, `--max-len <N>` | Length window for generation, 1–4 | 1 and 4 |
| `--categories <LIST>` | Comma-separated: `letter,digit,symbol,initialism,word,element,country,brandable,alphanumeric` | all |
| `--headless`, `--headed` | Browser with or without a window | window (headless on Linux without a display) |
| `--channel <NAME>` | `chromium`, `chrome` or `msedge` | `chromium` |
| `--delay-ms <MS>` | Pause between two checks | 1500 |
| `--daily-budget <N>` | Checks allowed per UTC day, across runs | 300 |
| `--max-attempts <N>` | Checks per candidate before it stays `UNKNOWN` | 2 |
| `--url <URL>` | Page to open | `https://puh.gg/signup` |
| `-y`, `--yes` | Never ask questions; use the defaults | off |

## How candidates are generated

puh.gg usernames may contain letters, numbers and the keyboard signs
`$ ! . _ -`, and a single character is a valid username. The generator builds
its pool from:

| Category | Examples | Source |
|---|---|---|
| `word` | `ox`, `neo`, `lux`, `aero`, `lord` | curated 2–4 letter words in English and other widely spoken languages |
| `initialism` | `api`, `ceo`, `html` | well-known abbreviations |
| `element` | `au`, `fe`, `xe` | chemical element symbols |
| `country` | `jp`, `de`, `br` | ISO 3166-1 alpha-2 codes |
| `letter`, `digit`, `symbol` | `x`, `7`, `$` | every allowed single character |
| `brandable` | `vex`, `zub`, `kira` | pronounceable invented names from phonotactic patterns |
| `alphanumeric` | `4u`, `b2b`, `c3po` | meaningful letter-and-digit combinations |

Candidates are normalised, de-duplicated, screened against a blocklist
(profanity, slurs and similar terms), filtered to the requested lengths and
categories, and sorted.

## How ranking works

Each candidate gets an integer score from 0 to 100:

| Component | Range | What it rewards |
|---|---:|---|
| Length | 0–50 | shorter names |
| Meaning | 0–22 | words and initialisms over invented names |
| Pronounceability | 0–14 | vowels, legal consonant clusters, familiar letter pairs |
| Looks | 0–8 | distinct letters, palindromes, no ambiguous characters |
| Brand fit | 0–6 | strong endings, one or two syllables, sharp letters |
| Penalties | −36–0 | digits, negative meanings, awkward spelling, unpronounceable invented names |

Candidates are ordered by score (highest first); ties are broken
alphabetically. The order therefore never changes between runs.

## Before you check usernames: puh.gg's terms

The Puh Network Terms of Service (<https://puh.gg/terms>, last updated
5 October 2026) say in section 3 that users may not attack, overload or scrape
the Service, get around rate limits or technical restrictions, or inflate
views or clicks with bots or scripts. This tool automates the username field
of the signup page in a real browser, so whether using it is acceptable under
those terms is your decision. Please read the current terms before you run
the browser autofill.

The automation is built to stay inside normal, visible use:

- It only fills the username field of the public signup page and reads the
  feedback shown on the page. It never submits the form, creates an account,
  or touches the email, invite-code or password steps.
- It uses the page's own interface. It does not call private APIs.
- It waits 1.5–2 seconds between checks and stops after 300 checks per day by
  default (`--delay-ms`, `--daily-budget`).
- It stops at once, without trying to get around anything, when the page
  shows a challenge, a CAPTCHA, a block or a rate-limit message.
- A name is only recorded as `AVAILABLE` when the page says so in words and
  the form does not contradict it. Everything else that cannot be read with
  certainty is `UNKNOWN`.

## How availability is checked

1. The Rust program starts `scripts/puh_checker.cjs` with Node.js. The script
   loads Playwright and opens the signup page in Chromium (or Chrome or Edge
   with `--channel`).
2. It looks for the username field by name, id, `autocomplete`, placeholder,
   label and `data-testid`, and falls back to the most plausible visible text
   input. If the page first shows an intro button such as "Claim now", it
   clicks it to reach the username step. A cookie banner in the way is
   dismissed.
3. For each candidate it types the name, waits until the page has stopped
   reacting (no pending requests, text stable), and collects what is visible:
   live regions, error elements, the text around the field, `aria-invalid`,
   and whether the continue button is disabled. Text that was already there
   with an empty field is ignored, and a success message is cleared before
   the next candidate so it can never be read twice.
4. The Rust side classifies the evidence:

   | Result | When |
   |---|---|
   | `INVALID` | the page calls the name invalid, not allowed, reserved, too short, … |
   | `TAKEN` | the page says the name is taken, already in use, not available, … |
   | `AVAILABLE` | the page says the name is available or free, and the field is not marked invalid and the continue button is not disabled |
   | `UNKNOWN` | no feedback, unrecognised or conflicting feedback, a positive message on a blocked form, or a failed check |

5. The result is written and flushed to `data/results.db` immediately, and the
   next candidate follows after the pause.

The script never clicks the form's submit button and never types into any
other field.

The sidecar reports a message with `error: true` when it is announced with
`role="alert"`, or when its class or `data-testid` mentions an error. A
success message on a page that uses `role="alert"` for every announcement is
therefore reported with `error: true` as well. This does not change the
result: "available" wording is only downgraded to `UNKNOWN` when the field is
marked `aria-invalid` or the continue button is disabled. The flag is only
used to decide whether wording that states a rule (for example "3 to 24
characters") is a rejection.

## Data files

Everything lives in `data/` (created on first run, never committed):

| File | Contents |
|---|---|
| `candidates.txt` | the ranked candidate queue, best first, one per line |
| `available.txt` | names the page reported as available |
| `taken.txt` | names that are already claimed |
| `invalid.txt` | names the page rejected as invalid |
| `unknown.txt` | names whose outcome could not be determined |
| `results.csv` | every result: username, status, category, score, length, time (UTC), attempts, page message |
| `results.db` | the record store the lists and the CSV are generated from |

`results.db` is not an SQLite file. To keep the program free of external
crates it is a small append-only record store: one tab-separated record per
line, each protected by a CRC-32 checksum. The last record for a username
wins, damaged lines are skipped and counted, and the file is compacted
automatically when it grows too large. Regenerating candidates merges the new
names into the queue and never removes or duplicates existing ones.

### Resuming

Every result is on disk as soon as it is read. If a run is interrupted
(Ctrl+C, a crash, a closed window), start it again: candidates that already
have a confirmed result are skipped. A candidate whose result is `UNKNOWN`
is tried once more on a later run (`--max-attempts`).

## GitHub Actions

### `build` workflow – every push and pull request

Runs on `ubuntu-latest` and `windows-latest`:

1. `cargo fmt --check`
2. `cargo check`
3. `cargo clippy -- -D warnings`
4. `cargo test`
5. `cargo build --release`

The executables are uploaded as the artifacts
`puh-username-finder-ubuntu-latest` and `puh-username-finder-windows-latest`.
Download them from the run page under **Artifacts**. A third job installs
Playwright and runs the browser test against the local test page described
below; it never contacts puh.gg.

### `run` workflow – manual

**Actions → run → Run workflow.** Inputs:

| Input | Meaning | Default |
|---|---|---|
| `limit` | number of candidates to generate and rank | 500 |
| `min_len`, `max_len` | length window, 1–4 | 1 and 4 |
| `categories` | comma-separated categories, blank for all | all |

The job runs the tests, builds the program, generates and ranks candidates,
exports the data files, writes a summary to the run page, and uploads
`candidates.txt`, the four status lists and `results.csv` as the artifact
`puh-username-finder-data`.

The workflow does not run the browser automation, and it does not pretend
otherwise: its summary says that no username was checked. Checking
availability needs a real browser on your own machine (`run.bat`, option 3 or
6).

## Testing

```sh
cargo test                 # unit and integration tests, no browser needed
cargo fmt --check
cargo clippy --all-targets -- -D warnings
```

The browser test is opt-in because it needs Node.js, Playwright and Chromium:

```sh
npm install
npx playwright install chromium
PUH_E2E=1 cargo test --test browser_e2e
```

It starts a tiny local web server for `tests/fixtures/mock_signup.html`, a
page that imitates the visible parts of a signup flow (intro button, username
field, inline feedback, a challenge page and a page without a username
field), and checks that the sidecar and the classifier report what the page
shows. It never contacts puh.gg.

### What has been verified, and what has not

- On Linux x86_64, `cargo fmt --check`, `cargo check --all-targets`,
  `cargo clippy --all-targets -- -D warnings`, `cargo test` and
  `cargo build --release` all pass.
- The `build` workflow has passed on `ubuntu-latest` and `windows-latest`
  (format, check, lint, test, release build) and its browser job has passed
  on `ubuntu-latest`.
- The browser automation passes end to end against the local test page:
  it finds the field, types each candidate, reads the feedback and returns
  `AVAILABLE`, `TAKEN`, `INVALID` and `UNKNOWN` exactly as the page dictates;
  a challenge page and a page without a username field stop the run; results
  are stored and a second run resumes.
- The machine this was built on could not reach puh.gg, so the live signup
  page's markup has not been inspected. The sidecar therefore looks for the
  field and the feedback in several ways. If the live page does not show
  inline feedback that the tool can read, results are `UNKNOWN` – it never
  guesses. No availability result in this repository comes from puh.gg.
- The Windows executable has been compiled on `windows-latest` but has not
  been run here, and `setup.bat` and `run.bat` have not been executed on
  Windows.
- The `run` workflow has not been dispatched (GitHub only starts manual
  workflows that exist on the default branch). The commands it runs were
  run by hand with the release executable and behave as described.

## Project layout

```
Cargo.toml, Cargo.lock      Rust package (no external crates)
package.json, package-lock.json   Playwright dependency for the sidecar
setup.bat, run.bat          Windows setup and launcher
src/main.rs                 terminal menu and commands
src/lib.rs                  library root and error type
src/generator.rs            candidate generation
src/ranking.rs              scoring and deterministic ordering
src/storage.rs              candidates, results and the record store
src/export.rs               text lists and CSV
src/browser.rs              sidecar protocol, classification, check runs
scripts/puh_checker.cjs     Playwright sidecar (Node.js)
tests/                      integration tests and the local test page
data/                       data files (created on first run)
.github/workflows/          build.yml and run.yml
```

## Troubleshooting

| Message | What to do |
|---|---|
| `cannot start Node.js` | Install Node.js 20 or newer, open a new terminal, run `setup.bat` again. |
| `Playwright is not installed` | Run `npm install` in the repository folder (or `setup.bat`). |
| `could not start the browser` | Run `npx playwright install chromium`, or use an installed browser: `check --channel chrome` or `--channel msedge`. |
| `could not find a username field` | The page changed, or a step that needs a person (for example an invite code) comes before the username. The message includes the text of the page. |
| `the site is showing a challenge` | The run stopped on purpose. Wait and try again later; the tool does not solve challenges. |
| Every result is `UNKNOWN` | The page shows no inline feedback the tool can read. Nothing is recorded as available. |
| `today's budget … is used up` | The daily limit was reached; run again tomorrow or raise `--daily-budget`. |

Environment variables for unusual setups: `PUH_NODE` (Node.js executable),
`PUH_CHECKER_SCRIPT` (path of `scripts/puh_checker.cjs`),
`PUH_BROWSER_CHANNEL`, `PUH_BROWSER_EXECUTABLE` (browser binary),
`PUH_BROWSER_ARGS` (comma-separated Chromium arguments).

## License

MIT – see [LICENSE](LICENSE).
