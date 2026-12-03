//! Deterministic username scoring and ranking.
//!
//! Every candidate gets an integer score between 0 and 100 built from six
//! components (length, meaning, pronounceability, visual quality, brand fit
//! and penalties). Scores are pure functions of the username and its
//! category, so ranking the same candidates always produces the same order.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use crate::generator::{self, Candidate, Category};

/// The most frequent English letter pairs. Each occurrence adds one point.
const TOP_BIGRAMS: &[&str] = &[
    "th", "he", "in", "er", "an", "re", "on", "at", "en", "nd", "ti", "es", "or", "te", "of", "ed",
    "is", "it", "al", "ar", "st", "to", "nt", "ng", "se", "ha", "as", "ou", "io", "le", "ve", "co",
    "me", "de", "hi", "ri", "ro", "ic", "ne", "ea", "ra", "ce", "li", "ch", "ll", "be", "ma", "si",
    "om", "ur",
];

/// Score contribution of the username length, indexed by length.
const LENGTH_SCORE: [i32; 5] = [0, 50, 38, 26, 15];

/// Single consonants that can start a syllable.
const ONSET: &[u8] = b"bcdfghjklmnprstvwyz";
/// Single consonants that can end a syllable.
const CODA: &[u8] = b"bcdfgklmnprstxz";
/// Consonant pairs that can start a syllable.
const ONSET_CLUSTERS: &[&str] = &[
    "bl", "br", "ch", "cl", "cr", "dr", "dw", "fl", "fr", "gh", "gl", "gr", "kl", "kn", "kr", "ph",
    "pl", "pr", "qu", "rh", "sc", "sh", "sk", "sl", "sm", "sn", "sp", "sq", "st", "sw", "th", "tr",
    "tw", "wh", "wr", "zh",
];
/// Consonant pairs that can end a syllable.
const CODA_CLUSTERS: &[&str] = &[
    "ch", "ck", "ct", "ff", "ft", "gh", "ks", "lb", "ld", "lf", "lk", "ll", "lm", "ln", "lp", "lt",
    "lv", "lz", "mb", "mp", "nd", "ng", "nk", "ns", "nt", "nz", "ph", "ps", "pt", "rb", "rc", "rd",
    "rf", "rg", "rk", "rl", "rm", "rn", "rp", "rs", "rt", "rv", "rz", "sh", "sk", "sp", "ss", "st",
    "th", "ts", "tt", "xt", "zz",
];
/// Three-consonant onsets whose last letter is not a plain consonant.
const THREE_CONSONANT_ONSETS: &[&str] = &["squ"];
/// Consonant pairs that only occur between vowels.
const MEDIAL_CLUSTERS: &[&str] = &["dg", "dj", "dz", "gn", "pn", "sj", "tj", "xy", "zr"];

/// Extra penalty for invented names that fail the pronunciation rules. It is
/// large enough that such a name can never reach the generator's quality
/// threshold (`generator::MIN_BRANDABLE_SCORE`), whatever its other merits.
/// Curated letter-and-digit names are exempt: they are listed for their
/// meaning, not for how they sound.
const UNPRONOUNCEABLE_PENALTY: i32 = 20;

/// Letters that make a name feel sharp and brandable.
const POWER_LETTERS: &[u8] = b"xzkvqjy";

/// Consonants that work well at the end of a name.
const STRONG_CODAS: &[u8] = b"nrslxktmpdcz";

/// The six components that make up a score.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScoreBreakdown {
    /// Rarity value of the length (shorter is better).
    pub length: i32,
    /// How much recognisable meaning the name carries.
    pub meaning: i32,
    /// How easy the name is to say (0-14).
    pub pronounce: i32,
    /// How clean and memorable the name looks (0-8).
    pub visual: i32,
    /// How well the name works as a brand (0-6).
    pub brand: i32,
    /// Negative adjustments (digits, negative meaning, awkward spelling).
    pub penalty: i32,
}

impl ScoreBreakdown {
    /// The final score, clamped to 0-100.
    pub fn total(&self) -> i32 {
        let raw =
            self.length + self.meaning + self.pronounce + self.visual + self.brand + self.penalty;
        raw.clamp(0, 100)
    }
}

/// A scored candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ranked {
    pub username: String,
    pub category: Category,
    pub score: i32,
    pub breakdown: ScoreBreakdown,
}

/// Scores a username in a given category.
pub fn score(username: &str, category: Category) -> ScoreBreakdown {
    let name = generator::normalize(username);
    ScoreBreakdown {
        length: length_score(&name),
        meaning: meaning_score(&name, category),
        pronounce: pronounce_score(&name, category),
        visual: visual_score(&name, category),
        brand: brand_score(&name, category),
        penalty: penalty_score(&name, category),
    }
}

/// Scores and sorts candidates: best first, ties broken alphabetically.
pub fn rank(candidates: Vec<Candidate>) -> Vec<Ranked> {
    let mut ranked: Vec<Ranked> = candidates.into_iter().map(rank_candidate).collect();
    ranked.sort_by(compare);
    ranked
}

/// Scores a single candidate.
pub fn rank_candidate(candidate: Candidate) -> Ranked {
    let breakdown = score(&candidate.username, candidate.category);
    Ranked {
        username: candidate.username,
        category: candidate.category,
        score: breakdown.total(),
        breakdown,
    }
}

/// Classifies and scores any short name.
pub fn rank_one(username: &str) -> Ranked {
    rank_candidate(Candidate {
        username: generator::normalize(username),
        category: generator::classify(username),
    })
}

/// The deterministic ordering: score descending, then username ascending.
pub fn compare(a: &Ranked, b: &Ranked) -> Ordering {
    b.score
        .cmp(&a.score)
        .then_with(|| a.username.cmp(&b.username))
        .then_with(|| a.category.cmp(&b.category))
}

/// Returns `true` when the name has a vowel, only legal consonant clusters
/// and no spelling traps such as a `q` without a `u`.
pub fn is_pronounceable(name: &str) -> bool {
    let name = generator::normalize(name);
    has_vowel(&name) && structure_penalty(&name) == 0
}

fn is_vowel(b: u8) -> bool {
    matches!(b, b'a' | b'e' | b'i' | b'o' | b'u')
}

fn has_vowel(name: &str) -> bool {
    name.bytes().any(|b| is_vowel(b) || b == b'y')
}

fn length_score(name: &str) -> i32 {
    LENGTH_SCORE.get(name.len()).copied().unwrap_or(0)
}

fn meaning_score(name: &str, category: Category) -> i32 {
    let first = name.as_bytes().first().copied().unwrap_or(0);
    match category {
        Category::Letter => 12 + letter_bonus(first),
        Category::Digit => 12 + digit_bonus(first),
        Category::Symbol => match first {
            b'$' => 18,
            b'!' => 17,
            b'.' => 14,
            b'_' => 13,
            _ => 12,
        },
        Category::Word => 22,
        Category::Initialism => 20,
        Category::Element => 18,
        Category::Country => 15,
        Category::Alphanumeric => 8,
        Category::Brandable => 0,
    }
}

fn letter_bonus(letter: u8) -> i32 {
    match letter {
        b'e' | b't' | b'a' | b'o' | b'i' | b'n' => 6,
        b's' | b'h' | b'r' | b'd' | b'l' | b'c' => 5,
        b'u' | b'm' | b'w' | b'f' | b'y' | b'p' => 4,
        b'v' | b'b' | b'g' | b'k' => 3,
        _ => 2,
    }
}

fn digit_bonus(digit: u8) -> i32 {
    match digit {
        b'7' => 5,
        b'8' => 4,
        b'0' | b'1' => 3,
        _ => 1,
    }
}

fn pronounce_score(name: &str, category: Category) -> i32 {
    let bonus = bigram_bonus(name);
    let strict = matches!(category, Category::Brandable | Category::Alphanumeric);
    if !strict {
        // Dictionary entries are already pronounceable; only reward familiar
        // letter pairs.
        return (10 + bonus).min(14);
    }
    let mut value = 8 + bonus + structure_penalty(name);
    if !has_vowel(name) {
        value -= 8;
    }
    value.clamp(0, 14)
}

fn bigram_bonus(name: &str) -> i32 {
    let mut hits = 0;
    for pair in name.as_bytes().windows(2) {
        if TOP_BIGRAMS.iter().any(|bigram| bigram.as_bytes() == pair) {
            hits += 1;
        }
    }
    hits.min(4)
}

/// Negative points for consonant clusters and edge letters that do not
/// occur in natural English words.
fn structure_penalty(name: &str) -> i32 {
    let bytes = name.as_bytes();
    let mut penalty = 0;
    let mut index = 0;
    while index < bytes.len() {
        if is_vowel(bytes[index]) {
            index += 1;
            continue;
        }
        let start = index;
        index = cluster_end(bytes, start);
        let cluster = &bytes[start..index];
        let at_start = start == 0;
        let at_end = index == bytes.len();
        penalty += cluster_penalty(cluster, at_start, at_end);
        if cluster.len() == 1 {
            // A lone consonant at an edge must be one that English allows there.
            if at_start && !ONSET.contains(&cluster[0]) {
                penalty += 2;
            }
            if at_end && !CODA.contains(&cluster[0]) {
                penalty += 4;
            }
        }
    }
    let vowel_count = bytes.iter().filter(|byte| is_vowel(**byte)).count();
    if vowel_count == 0 {
        // Nothing to pronounce: only the edges were judged above.
        return penalty;
    }
    if name.contains('q') && !name.contains("qu") {
        penalty -= 10;
    }
    penalty
}

/// End of the consonant cluster that starts at `start`. The `u` of a `qu`
/// pair belongs to the consonant cluster ("quick" starts with `qu`, not `q`).
fn cluster_end(bytes: &[u8], start: usize) -> usize {
    let mut index = start;
    while index < bytes.len() && !is_vowel(bytes[index]) {
        if bytes[index] == b'q' && bytes.get(index + 1) == Some(&b'u') {
            index += 2;
        } else {
            index += 1;
        }
    }
    index
}

fn as_str(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap_or_default()
}

fn cluster_penalty(cluster: &[u8], at_start: bool, at_end: bool) -> i32 {
    match cluster.len() {
        1 => 0,
        2 => {
            let pair = as_str(cluster);
            let onset = ONSET_CLUSTERS.contains(&pair);
            let coda = CODA_CLUSTERS.contains(&pair);
            let medial = MEDIAL_CLUSTERS.contains(&pair);
            let medial_position = !at_start && !at_end;
            let whole_word = at_start && at_end;
            let legal = (at_start && onset)
                || (at_end && coda)
                || (medial_position && (onset || coda || medial))
                || (whole_word && (onset || coda));
            if legal {
                0
            } else {
                -5
            }
        }
        3 => {
            let head = as_str(&cluster[..2]);
            let tail = as_str(&cluster[1..]);
            let first = cluster[0];
            let last = cluster[2];
            let whole = as_str(cluster);
            let starts = at_start
                && (THREE_CONSONANT_ONSETS.contains(&whole)
                    || (ONSET_CLUSTERS.contains(&head) && ONSET.contains(&last)));
            let elsewhere = (at_end || !at_start)
                && ((ONSET_CLUSTERS.contains(&head) && CODA.contains(&last))
                    || (ONSET.contains(&first) && CODA_CLUSTERS.contains(&tail)));
            if starts || elsewhere {
                0
            } else {
                -6
            }
        }
        _ => -6,
    }
}

fn visual_score(name: &str, category: Category) -> i32 {
    let chars: Vec<char> = name.chars().collect();
    let mut value = 4;
    if chars.len() >= 3 && chars.iter().eq(chars.iter().rev()) {
        value += 2; // palindromes are easy to remember
    }
    if chars.iter().all(|c| c.is_ascii_lowercase()) {
        value += 1;
    }
    if chars.len() >= 3 {
        let distinct = chars.iter().collect::<BTreeSet<_>>().len();
        if distinct == chars.len() {
            value += 1;
        } else if distinct == 1 {
            value -= 2;
        }
    }
    if category == Category::Alphanumeric {
        let ambiguous = chars
            .iter()
            .filter(|c| matches!(c, 'l' | '1' | 'i' | 'o' | '0'))
            .count();
        value -= ambiguous as i32;
    }
    value.clamp(0, 8)
}

fn brand_score(name: &str, category: Category) -> i32 {
    match category {
        Category::Word | Category::Initialism | Category::Element | Category::Country => 5,
        Category::Letter | Category::Digit | Category::Symbol => 4,
        Category::Brandable | Category::Alphanumeric => {
            let bytes = name.as_bytes();
            let first = bytes.first().copied().unwrap_or(0);
            let last = bytes.last().copied().unwrap_or(0);
            let mut value = 2;
            if is_vowel(last) || STRONG_CODAS.contains(&last) {
                value += 2;
            }
            if !is_vowel(first) || matches!(first, b'a' | b'e' | b'o') {
                value += 1;
            } else {
                value -= 1;
            }
            let syllables = count_syllables(name);
            if (1..=2).contains(&syllables) {
                value += 1;
            }
            if bytes.iter().any(|b| POWER_LETTERS.contains(b)) {
                value += 1;
            }
            value.clamp(0, 6)
        }
    }
}

fn count_syllables(name: &str) -> usize {
    let mut count = 0;
    let mut in_vowel = false;
    for byte in name.bytes() {
        let vowel = is_vowel(byte) || byte == b'y';
        if vowel && !in_vowel {
            count += 1;
        }
        in_vowel = vowel;
    }
    count
}

fn penalty_score(name: &str, category: Category) -> i32 {
    let mut penalty = 0;
    let digits = name.bytes().filter(|b| b.is_ascii_digit()).count() as i32;
    penalty -= (digits * 3).min(9);
    if generator::is_negative(name) {
        penalty -= 6;
    }
    if name.contains('q') && !name.contains("qu") {
        // A "q" that is not followed by "u" cannot be read aloud at all.
        penalty -= 12;
    }
    if category == Category::Brandable && !is_pronounceable(name) {
        penalty -= UNPRONOUNCEABLE_PENALTY;
    }
    if category == Category::Brandable {
        for pair in name.as_bytes().windows(2) {
            if pair[0] == pair[1] {
                penalty -= 2;
            }
        }
        if name.contains('j') {
            penalty -= 1;
        }
    }
    if category == Category::Alphanumeric {
        penalty -= 2;
    }
    penalty
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generator::Generator;

    fn total(name: &str, category: Category) -> i32 {
        score(name, category).total()
    }

    #[test]
    fn shorter_names_score_higher() {
        assert!(total("a", Category::Letter) > total("ox", Category::Word));
        assert!(total("ox", Category::Word) > total("neo", Category::Word));
        assert!(total("neo", Category::Word) > total("aero", Category::Word));
    }

    #[test]
    fn dictionary_words_beat_invented_names() {
        assert!(total("lux", Category::Word) > total("zub", Category::Brandable));
        assert!(total("api", Category::Initialism) > total("zub", Category::Brandable));
        assert!(total("au", Category::Element) > total("zub", Category::Brandable));
    }

    #[test]
    fn negative_words_are_penalised() {
        let negative = score("die", Category::Word);
        let neutral = score("ace", Category::Word);
        assert_eq!(negative.penalty, -6);
        assert_eq!(neutral.penalty, 0);
        assert!(negative.total() < neutral.total());
    }

    #[test]
    fn digits_reduce_the_score() {
        let alpha = score("no1", Category::Alphanumeric);
        let word = score("neo", Category::Word);
        assert!(alpha.penalty < 0);
        assert!(alpha.total() < word.total());
    }

    #[test]
    fn palindromes_get_a_visual_bonus() {
        assert_eq!(visual_score("otto", Category::Word), 7);
        assert_eq!(visual_score("abcd", Category::Word), 6);
        assert_eq!(visual_score("aaaa", Category::Brandable), 5);
    }

    #[test]
    fn scores_stay_within_bounds() {
        for candidate in Generator::default().generate() {
            let value = total(&candidate.username, candidate.category);
            assert!(
                (0..=100).contains(&value),
                "{} scored {value}",
                candidate.username
            );
        }
    }

    #[test]
    fn ranking_is_sorted_and_deterministic() {
        let candidates = Generator::default().generate();
        let first = rank(candidates.clone());
        let second = rank(candidates);
        assert_eq!(first, second);
        assert!(first
            .windows(2)
            .all(|pair| compare(&pair[0], &pair[1]) != Ordering::Greater));
        assert_eq!(
            first[0].username.len(),
            1,
            "a single character should rank first"
        );
        assert!(first.iter().any(|r| r.username == "ox"));
    }

    #[test]
    fn ties_are_broken_alphabetically() {
        let candidates = vec![
            Candidate {
                username: "g".into(),
                category: Category::Letter,
            },
            Candidate {
                username: "b".into(),
                category: Category::Letter,
            },
            Candidate {
                username: "a".into(),
                category: Category::Letter,
            },
        ];
        let ranked = rank(candidates);
        let names: Vec<&str> = ranked.iter().map(|r| r.username.as_str()).collect();
        assert_eq!(
            names,
            ["a", "b", "g"],
            "equal scores must be ordered alphabetically"
        );
        assert_eq!(
            ranked[1].score, ranked[2].score,
            "letters b and g should tie"
        );
    }

    #[test]
    fn breakdown_total_is_clamped() {
        let huge = ScoreBreakdown {
            length: 80,
            meaning: 80,
            pronounce: 14,
            visual: 8,
            brand: 6,
            penalty: 0,
        };
        assert_eq!(huge.total(), 100);
        let negative = ScoreBreakdown {
            penalty: -500,
            ..ScoreBreakdown::default()
        };
        assert_eq!(negative.total(), 0);
    }

    #[test]
    fn pronounceability_rules() {
        for good in ["vex", "aero", "zub", "storm", "quick", "strong"] {
            assert!(is_pronounceable(good), "{good} should be pronounceable");
        }
        for bad in ["xkcd", "bzzt", "qat", "jazzq"] {
            assert!(!is_pronounceable(bad), "{bad} should not be pronounceable");
        }
    }

    #[test]
    fn awkward_clusters_and_edges_are_penalised() {
        assert!(structure_penalty("bzzk") < 0);
        assert!(structure_penalty("trxk") < 0);
        assert_eq!(structure_penalty("vex"), 0);
        assert_eq!(structure_penalty("storm"), 0);
        assert_eq!(structure_penalty("quick"), 0);
        assert_eq!(structure_penalty("strong"), 0);
    }

    #[test]
    fn rank_one_classifies_and_scores() {
        let ranked = rank_one("  OX ");
        assert_eq!(ranked.username, "ox");
        assert_eq!(ranked.category, Category::Word);
        assert_eq!(ranked.score, total("ox", Category::Word));
    }

    #[test]
    fn scoring_is_case_insensitive() {
        assert_eq!(score("OX", Category::Word), score("ox", Category::Word));
    }
}
