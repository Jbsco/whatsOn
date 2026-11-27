//! Fuzzy library search for the queue picker (#224).
//!
//! A query splits into words, and an item matches when every word matches
//! its title, its nearest folders, or failing those its full path. Ranking
//! goes exact word, word prefix, inside a word, across a word boundary,
//! then fuzzy (an abbreviation or one typo, for words without digits);
//! title matches outrank folder matches. Every item a plain substring
//! search finds is still found.

use crate::core::MediaItem;
use std::cmp::Ordering;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};

const EXACT: u32 = 100;
const PREFIX: u32 = 80;
const INFIX: u32 = 55;
const JOINED: u32 = 45;
const FUZZY: u32 = 30;
const FUZZY_MIN: u32 = 12;
const TYPO: u32 = 25;
const TYPO_PREFIX: u32 = 20;
const FLOOR: u32 = 5;

const ALL_IN_TITLE: u32 = 15;
const ADJACENT: u32 = 12;
const TITLE_START: u32 = 10;
const IN_ORDER: u32 = 5;

/// Path components searched as words besides the title: the file name and
/// its two nearest folders (typically the show and season).
const NEAR_COMPONENTS: usize = 3;

/// Lowercase alphanumeric runs of `text`.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// One bit per character class; a word missing a token's character
/// cannot match it, which rejects most fuzzy candidates cheaply.
fn char_mask(text: &str) -> u32 {
    text.chars().fold(0, |mask, c| {
        let bit = match c {
            'a'..='z' => c as u32 - 'a' as u32,
            '0'..='9' => 26 + (c as u32 - '0' as u32) % 4,
            _ => 30 + (c as u32) % 2,
        };
        mask | 1 << bit
    })
}

/// A word's byte range in its joined text, and its character mask.
struct Span {
    start: u16,
    end: u16,
    mask: u32,
}

/// Words joined by single spaces, with each word's span.
struct Words {
    text: Box<str>,
    spans: Box<[Span]>,
}

impl Words {
    fn new(words: &[String]) -> Self {
        let text = words.join(" ");
        let mut spans = Vec::with_capacity(words.len());
        let mut at = 0;
        for w in words {
            let (Ok(start), Ok(end)) = (u16::try_from(at), u16::try_from(at + w.len())) else {
                break;
            };
            spans.push(Span {
                start,
                end,
                mask: char_mask(w),
            });
            at += w.len() + 1;
        }
        Self {
            text: text.into_boxed_str(),
            spans: spans.into_boxed_slice(),
        }
    }

    fn iter(&self) -> impl Iterator<Item = (&str, u32)> {
        self.spans
            .iter()
            .map(|s| (&self.text[s.start as usize..s.end as usize], s.mask))
    }
}

/// One library item's text, normalized once per library snapshot.
struct SearchKey {
    title: Words,
    title_joined: Box<str>,
    near: Words,
    full_path: Box<str>,
    title_chars: u32,
}

impl SearchKey {
    fn new(title: &str, path: &Path) -> Self {
        let title_words = words(title);
        let components: Vec<_> = path.iter().collect();
        let near_from = components.len().saturating_sub(NEAR_COMPONENTS);
        let near_words: Vec<String> = components[near_from..]
            .iter()
            .flat_map(|c| words(&c.to_string_lossy()))
            .collect();
        Self {
            title: Words::new(&title_words),
            title_joined: title_words.concat().into_boxed_str(),
            near: Words::new(&near_words),
            full_path: path.to_string_lossy().to_lowercase().into_boxed_str(),
            title_chars: title.chars().count() as u32,
        }
    }
}

/// One word of a query.
struct Token {
    text: String,
    mask: u32,
    chars: usize,
    fuzzy: bool,
}

impl Token {
    fn new(text: String) -> Self {
        let chars = text.chars().count();
        Self {
            mask: char_mask(&text),
            fuzzy: chars >= 3 && !text.chars().any(char::is_numeric),
            chars,
            text,
        }
    }
}

/// A parsed search: its words, deduplicated, in the order typed.
pub struct Query {
    tokens: Vec<Token>,
    pairs: Vec<String>,
}

impl Query {
    pub fn parse(text: &str) -> Self {
        let mut seen: Vec<String> = Vec::new();
        for w in words(text) {
            if !seen.contains(&w) {
                seen.push(w);
            }
        }
        Self {
            pairs: seen.windows(2).map(|p| p.join(" ")).collect(),
            tokens: seen.into_iter().map(Token::new).collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }
}

/// Best occurrence of `tok` in space-joined words, with its byte offset.
/// Tokens hold no spaces, so a match never spans two words.
fn direct(hay: &str, tok: &str) -> Option<(u32, usize)> {
    let bytes = hay.as_bytes();
    let mut best: Option<(u32, usize)> = None;
    for (i, _) in hay.match_indices(tok) {
        let end = i + tok.len();
        let starts = i == 0 || bytes[i - 1] == b' ';
        let ends = end == hay.len() || bytes[end] == b' ';
        let tier = match (starts, ends) {
            (true, true) => EXACT,
            (true, false) => PREFIX,
            _ => INFIX,
        };
        if best.is_none_or(|(b, _)| tier > b) {
            best = Some((tier, i));
        }
        if tier == EXACT {
            break;
        }
    }
    best
}

/// Gap of the shortest in-order match of `tok` inside `word` starting at
/// the word's first character, when the match is no longer than twice the
/// token.
fn anchored_gap(tok: &str, word: &str, tok_chars: usize) -> Option<usize> {
    let mut wc = word.chars().enumerate();
    let mut tc = tok.chars();
    let first = tc.next()?;
    if wc.next().map(|(_, c)| c) != Some(first) {
        return None;
    }
    let mut last = 0;
    for t in tc {
        loop {
            let (i, c) = wc.next()?;
            if c == t {
                last = i;
                break;
            }
        }
    }
    let gap = last + 1 - tok_chars;
    (gap <= tok_chars).then_some(gap)
}

/// Whether `a` and `b` are at most one edit apart: one substitution,
/// insertion, deletion, or swap of adjacent characters.
fn within_one_edit(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        one_edit(a.as_bytes(), b.as_bytes())
    } else {
        let a: Vec<char> = a.chars().collect();
        let b: Vec<char> = b.chars().collect();
        one_edit(&a, &b)
    }
}

fn one_edit<T: PartialEq>(a: &[T], b: &[T]) -> bool {
    if a == b {
        return true;
    }
    let (n, m) = (a.len(), b.len());
    if n.abs_diff(m) > 1 {
        return false;
    }
    let i = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    match n.cmp(&m) {
        Ordering::Equal => {
            a[i + 1..] == b[i + 1..]
                || (i + 1 < n && a[i] == b[i + 1] && a[i + 1] == b[i] && a[i + 2..] == b[i + 2..])
        }
        Ordering::Greater => a[i + 1..] == b[i..],
        Ordering::Less => a[i..] == b[i + 1..],
    }
}

fn first_chars(text: &str, n: usize) -> &str {
    text.char_indices().nth(n).map_or(text, |(i, _)| &text[..i])
}

/// Fuzzy tier of `tok` against single words: an abbreviation anchored at
/// a word start (3+ letters) or one typo (4+ letters). Tokens with digits
/// (episode codes, years) match literally only.
fn fuzzy(words: &Words, tok: &Token) -> u32 {
    if !tok.fuzzy {
        return 0;
    }
    let mut best = 0;
    for (w, mask) in words.iter() {
        let missing = (tok.mask & !mask).count_ones();
        if missing > 1 {
            continue;
        }
        if missing == 0 {
            if let Some(gap) = anchored_gap(&tok.text, w, tok.chars) {
                best = best.max(FUZZY.saturating_sub(2 * gap as u32).max(FUZZY_MIN));
            }
        }
        if tok.chars >= 4 {
            let w_chars = w.chars().count();
            if w_chars + 1 < tok.chars {
                continue;
            }
            if w_chars <= tok.chars + 1 {
                if within_one_edit(&tok.text, w) {
                    best = best.max(TYPO);
                }
            } else if within_one_edit(&tok.text, first_chars(w, tok.chars)) {
                best = best.max(TYPO_PREFIX);
            }
        }
    }
    best
}

/// A token's score on one item, whether the title supplied it, and the
/// byte offset of a direct title match.
fn token_score(tok: &Token, key: &SearchKey) -> Option<(u32, bool, Option<usize>)> {
    let t = tok.text.as_str();
    let title = direct(&key.title.text, t)
        .map(|(s, at)| (s, Some(at)))
        .or_else(|| key.title_joined.contains(t).then_some((JOINED, None)));
    let near = direct(&key.near.text, t).map(|(s, _)| s / 2);
    match (title, near) {
        (Some((ts, _)), Some(ns)) if ns > ts => return Some((ns, false, None)),
        (Some((ts, at)), _) => return Some((ts, true, at)),
        (None, Some(ns)) => return Some((ns, false, None)),
        (None, None) => {}
    }
    let title_fuzzy = fuzzy(&key.title, tok);
    let near_fuzzy = fuzzy(&key.near, tok) / 2;
    if title_fuzzy > 0 && title_fuzzy >= near_fuzzy {
        return Some((title_fuzzy, true, None));
    }
    if near_fuzzy > 0 {
        return Some((near_fuzzy, false, None));
    }
    key.full_path.contains(t).then_some((FLOOR, false, None))
}

fn score(query: &Query, key: &SearchKey) -> Option<u32> {
    let mut total = 0;
    let mut all_in_title = true;
    let mut offsets = Vec::with_capacity(query.tokens.len());
    for tok in &query.tokens {
        let (s, in_title, at) = token_score(tok, key)?;
        total += s;
        all_in_title &= in_title;
        offsets.push(at);
    }
    if all_in_title {
        total += ALL_IN_TITLE;
    }
    if offsets.first() == Some(&Some(0)) {
        total += TITLE_START;
    }
    for pair in &query.pairs {
        if key.title.text.contains(pair.as_str()) || key.near.text.contains(pair.as_str()) {
            total += ADJACENT;
        }
    }
    let ordered = offsets
        .windows(2)
        .all(|w| matches!(w, [Some(a), Some(b)] if a < b));
    if offsets.len() > 1 && ordered {
        total += IN_ORDER;
    }
    Some(total)
}

/// Search keys for one library snapshot, index-aligned with it.
pub struct LibraryIndex {
    keys: Vec<SearchKey>,
}

impl LibraryIndex {
    pub fn build(media: &[MediaItem]) -> Self {
        Self {
            keys: media
                .iter()
                .map(|m| SearchKey::new(&m.display_name(), &m.path))
                .collect(),
        }
    }

    /// Positions in the snapshot of the best `limit` matches, best first,
    /// with the number of all matches. Ties go to the shorter title, then
    /// path order.
    pub fn search(&self, media: &[MediaItem], query: &Query, limit: usize) -> (Vec<usize>, usize) {
        let mut hits: Vec<(u32, usize)> = self
            .keys
            .iter()
            .enumerate()
            .filter_map(|(i, key)| score(query, key).map(|s| (s, i)))
            .collect();
        let total = hits.len();
        if limit == 0 {
            return (Vec::new(), total);
        }
        let rank = |a: &(u32, usize), b: &(u32, usize)| {
            b.0.cmp(&a.0)
                .then(self.keys[a.1].title_chars.cmp(&self.keys[b.1].title_chars))
                .then_with(|| media[a.1].path.cmp(&media[b.1].path))
        };
        if hits.len() > limit {
            hits.select_nth_unstable_by(limit - 1, rank);
            hits.truncate(limit);
        }
        hits.sort_by(rank);
        (hits.into_iter().map(|(_, i)| i).collect(), total)
    }
}

/// A library snapshot and the index built from it.
type Indexed = (Arc<Vec<MediaItem>>, Arc<LibraryIndex>);

static INDEX: LazyLock<Mutex<Option<Indexed>>> = LazyLock::new(|| Mutex::new(None));

/// The index of a library snapshot, built on first use and rebuilt when the
/// media cache hands out a new snapshot.
pub fn index_for(media: &Arc<Vec<MediaItem>>) -> Arc<LibraryIndex> {
    let mut slot = INDEX.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((snapshot, index)) = slot.as_ref() {
        if Arc::ptr_eq(snapshot, media) {
            return index.clone();
        }
    }
    let index = Arc::new(LibraryIndex::build(media));
    *slot = Some((media.clone(), index.clone()));
    index
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::types::{MediaId, MediaType};
    use chrono::Duration;
    use std::path::PathBuf;

    fn item(path: &str) -> MediaItem {
        MediaItem::new(
            MediaId::new(path),
            PathBuf::from(path),
            Duration::seconds(1500),
            MediaType::Episode,
        )
    }

    fn library(paths: &[&str]) -> Vec<MediaItem> {
        paths.iter().map(|p| item(p)).collect()
    }

    /// Display names of the matches for `q`, best first.
    fn found(media: &[MediaItem], q: &str) -> Vec<String> {
        let index = LibraryIndex::build(media);
        let (hits, _) = index.search(media, &Query::parse(q), 50);
        hits.iter().map(|&i| media[i].display_name()).collect()
    }

    const LIB: &[&str] = &[
        "/srv/media/shows/Some Show/Season 1/Some.Show.S01E01.Pilot.mkv",
        "/srv/media/shows/Some Show/Season 1/Some.Show.S01E02.The.Backlot.mkv",
        "/srv/media/shows/Some Show/Season 2/Some.Show.S02E01.Night.Host.mkv",
        "/srv/media/shows/Show Sequel/Show.Sequel.S01E01.mkv",
        "/srv/media/shows/Nova The Animation/[grp]_Nova_The_Animation_-_03_[720p].mkv",
        "/srv/media/movies/Backlot Heist (1999)/Backlot.Heist.1999.1080p.mkv",
        "/srv/media/movies/Showboat Nights/Showboat.Nights.mkv",
    ];

    #[test]
    fn words_split_on_punctuation_and_lowercase() {
        assert_eq!(
            words("[grp]_Nova_The.Animation-03 (720p)"),
            vec!["grp", "nova", "the", "animation", "03", "720p"]
        );
        assert!(Query::parse(" .-_ ").is_empty());
    }

    #[test]
    fn every_query_word_must_match() {
        let media = library(LIB);
        assert_eq!(
            found(&media, "backlot heist"),
            vec!["Backlot.Heist.1999.1080p"]
        );
        assert!(found(&media, "backlot zebra").is_empty());
    }

    #[test]
    fn word_order_and_separators_do_not_matter() {
        let media = library(LIB);
        let a = found(&media, "s01e02 some show");
        let b = found(&media, "Some.Show S01E02");
        assert_eq!(a, vec!["Some.Show.S01E02.The.Backlot"]);
        assert_eq!(a, b);
    }

    #[test]
    fn exact_word_beats_prefix_beats_infix() {
        let media = library(&[
            "/m/Showboat.Nights.mkv",
            "/m/Some.Show.Finale.mkv",
            "/m/Roadshow.Live.mkv",
        ]);
        assert_eq!(
            found(&media, "show"),
            vec!["Some.Show.Finale", "Showboat.Nights", "Roadshow.Live"]
        );
    }

    #[test]
    fn title_match_beats_folder_match() {
        let media = library(&[
            "/m/Pilot/Other.Program.E01.mkv",
            "/m/Season 1/Some.Show.Pilot.mkv",
        ]);
        assert_eq!(
            found(&media, "pilot"),
            vec!["Some.Show.Pilot", "Other.Program.E01"]
        );
    }

    #[test]
    fn season_folder_ranks_its_episodes_first() {
        let media = library(LIB);
        let hits = found(&media, "some show season 2");
        assert_eq!(
            hits.first().map(String::as_str),
            Some("Some.Show.S02E01.Night.Host")
        );
        assert!(!hits.contains(&"Some.Show.S01E01.Pilot".to_string()));
    }

    #[test]
    fn a_word_spanning_a_separator_matches() {
        let media = library(LIB);
        assert_eq!(found(&media, "showsequel"), vec!["Show.Sequel.S01E01"]);
    }

    #[test]
    fn one_typo_matches_and_ranks_below_exact() {
        let media = library(&["/m/Backlot.Heist.mkv", "/m/Blacklot.Story.mkv"]);
        assert_eq!(
            found(&media, "backlot"),
            vec!["Backlot.Heist", "Blacklot.Story"]
        );
        assert_eq!(found(&media, "bakclot"), vec!["Backlot.Heist"]);
        assert_eq!(found(&media, "heits"), vec!["Backlot.Heist"]);
    }

    #[test]
    fn typos_in_whole_and_partly_typed_words_match() {
        let media = library(LIB);
        let nova = vec!["[grp]_Nova_The_Animation_-_03_[720p]".to_string()];
        assert_eq!(found(&media, "animtion 03"), nova);
        assert_eq!(found(&media, "anmia 03"), nova);
    }

    #[test]
    fn abbreviation_anchored_at_word_start_matches() {
        let media = library(LIB);
        assert_eq!(found(&media, "hst 1999"), vec!["Backlot.Heist.1999.1080p"]);
        assert!(found(&media, "xyzq").is_empty());
    }

    #[test]
    fn three_letter_tokens_get_no_typo_tolerance() {
        let media = library(&["/m/Abc.mkv"]);
        assert!(found(&media, "acb").is_empty());
        assert_eq!(found(&media, "abc"), vec!["Abc"]);
    }

    #[test]
    fn tokens_with_digits_match_literally() {
        let media = library(LIB);
        assert_eq!(
            found(&media, "s01e02"),
            vec!["Some.Show.S01E02.The.Backlot"]
        );
        assert!(found(&media, "1998").is_empty());
    }

    #[test]
    fn full_path_is_the_floor() {
        let media = library(LIB);
        assert_eq!(found(&media, "movies srv").len(), 2);
        assert_eq!(found(&media, "media").len(), LIB.len());
    }

    #[test]
    fn adjacent_words_and_title_start_rank_first() {
        let media = library(&[
            "/m/Night.Host.Live.mkv",
            "/m/Host.of.the.Night.mkv",
            "/m/Late.Night.Host.mkv",
        ]);
        assert_eq!(
            found(&media, "night host"),
            vec!["Night.Host.Live", "Late.Night.Host", "Host.of.the.Night"]
        );
    }

    #[test]
    fn every_substring_match_is_still_found() {
        let media = library(LIB);
        for needle in [
            "S01E0",
            "w Seq",
            "eason 2/Some.Sh",
            "_Nova_",
            "1080",
            ".mkv",
        ] {
            let n = needle.to_lowercase();
            let old: Vec<String> = media
                .iter()
                .filter(|m| {
                    m.display_name().to_lowercase().contains(&n)
                        || m.path.to_string_lossy().to_lowercase().contains(&n)
                })
                .map(MediaItem::display_name)
                .collect();
            assert!(!old.is_empty(), "{needle:?} found nothing to compare");
            let new = found(&media, needle);
            for name in &old {
                assert!(new.contains(name), "{needle:?} lost {name:?}");
            }
        }
    }

    #[test]
    fn limit_keeps_the_best_and_counts_all() {
        let media = library(LIB);
        let index = LibraryIndex::build(&media);
        let (hits, total) = index.search(&media, &Query::parse("show"), 2);
        assert_eq!(total, 6);
        assert_eq!(hits.len(), 2);
        let (all, _) = index.search(&media, &Query::parse("show"), 50);
        assert_eq!(hits, all[..2]);
        assert!(index.search(&media, &Query::parse("show"), 0).0.is_empty());
    }

    #[test]
    fn one_edit_distance() {
        assert!(within_one_edit("heist", "heist"));
        assert!(within_one_edit("heits", "heist"));
        assert!(within_one_edit("hest", "heist"));
        assert!(within_one_edit("heiist", "heist"));
        assert!(within_one_edit("haist", "heist"));
        assert!(!within_one_edit("hiets", "heist"));
        assert!(!within_one_edit("he", "heist"));
    }

    #[test]
    fn index_is_reused_until_the_snapshot_changes() {
        let a = Arc::new(library(LIB));
        let first = index_for(&a);
        assert!(Arc::ptr_eq(&first, &index_for(&a)));
        let b = Arc::new(library(LIB));
        assert!(!Arc::ptr_eq(&first, &index_for(&b)));
    }
}
