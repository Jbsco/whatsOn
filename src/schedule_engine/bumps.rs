/*******************************************************************************
 *  Bump affinity - show-affine bump classification and selection
 *
 *  Many bumps reference specific shows ("Boondocks is next"). Between show X
 *  and show Y, the bump must never reference some OTHER show — the classifier
 *  detects which show(s) a bump references and the selector enforces:
 *
 *    prefer affine(Y)  ("up next" semantics)
 *    else  affine(X)
 *    else  generic (no detected affinity — always eligible)
 *    HARD RULE: a bump affine to any show ∉ {X, Y} is never eligible.
 *
 *  Classification is normalized token-boundary matching of show match-keys
 *  against bump filenames: the show's normalized name (leading articles
 *  stripped), configured aliases, and a best-effort acronym (`to` → `2`,
 *  e.g. space-ghost-coast-to-coast → sgc2c). A minimum length guards against
 *  short-name false positives.
 ******************************************************************************/

use crate::core::media::MediaItem;
use std::collections::{HashMap, HashSet};

/// Minimum character length for substring match keys (acronyms are exempt —
/// they only match as whole tokens).
const MIN_KEY_LEN: usize = 5;
/// Minimum length for acronym keys (whole-token matched)
const MIN_ACRONYM_LEN: usize = 3;

/// Generic words that make terrible show-identity keys: library dirs named
/// like these (e.g. a literal "videos" folder) would wrongly claim hundreds
/// of bumps and block them everywhere via the hard rule.
const KEY_STOPLIST: &[&str] = &[
    "video", "videos", "movie", "movies", "music", "shows", "series", "anime", "tank", "flowers",
    "misc", "other", "extras", "backup", "temp", "new",
];

/// A show identity and the normalized keys that mark a bump as referencing it
#[derive(Debug, Clone)]
pub struct ShowKeys {
    /// Canonical show key (normalized name, articles stripped)
    pub key: String,
    /// Substring keys (matched at token boundaries, MIN_KEY_LEN+)
    pub substrings: Vec<String>,
    /// Whole-token keys (acronyms, MIN_ACRONYM_LEN+)
    pub tokens: Vec<String>,
}

/// Normalize like the schedule resolver: lowercase, non-alphanumeric runs
/// collapse to single hyphens.
pub fn normalize(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut pending_hyphen = false;
    for c in name.chars() {
        if c.is_alphanumeric() {
            if pending_hyphen && !out.is_empty() {
                out.push('-');
            }
            pending_hyphen = false;
            out.extend(c.to_lowercase());
        } else {
            pending_hyphen = true;
        }
    }
    out
}

/// Strip leading articles from a normalized name ("the-boondocks" → "boondocks")
fn strip_article(name: &str) -> &str {
    for art in ["the-", "a-", "an-"] {
        if let Some(rest) = name.strip_prefix(art) {
            if !rest.is_empty() {
                return rest;
            }
        }
    }
    name
}

/// Best-effort acronym of a normalized name: first char of each token,
/// with the token "to" contributing "2" (broadcast shorthand):
/// space-ghost-coast-to-coast → sgc2c, aqua-teen-hunger-force → athf.
fn acronym(normalized: &str) -> String {
    normalized
        .split('-')
        .filter(|t| !t.is_empty())
        .map(|t| {
            if t == "to" {
                '2'
            } else {
                t.chars().next().unwrap_or('-')
            }
        })
        .collect()
}

/// Build match keys for one show name (+ configured aliases)
pub fn show_keys(name: &str, aliases: &[String]) -> ShowKeys {
    let norm = normalize(name);
    let stripped = strip_article(&norm).to_string();

    let mut substrings = Vec::new();
    let mut tokens = Vec::new();

    for cand in std::iter::once(stripped.clone()).chain(aliases.iter().map(|a| normalize(a))) {
        if cand.len() >= MIN_KEY_LEN && !substrings.contains(&cand) {
            substrings.push(cand.clone());
        } else if cand.len() >= MIN_ACRONYM_LEN && !tokens.contains(&cand) {
            // Short aliases (e.g. "athf") match as whole tokens only
            tokens.push(cand.clone());
        }
    }
    let acr = acronym(&stripped);
    if acr.len() >= MIN_ACRONYM_LEN && acr != stripped && !tokens.contains(&acr) {
        tokens.push(acr);
    }

    ShowKeys {
        key: stripped,
        substrings,
        tokens,
    }
}

/// True if `key` occurs in `haystack` (both normalized) at token boundaries
fn token_boundary_contains(haystack: &str, key: &str) -> bool {
    let padded = format!("-{}-", haystack);
    padded.contains(&format!("-{}-", key))
        || haystack == key
        || haystack.starts_with(&format!("{}-", key))
        || haystack.ends_with(&format!("-{}", key))
}

/// Classifier: maps each bump to the set of show keys it references
pub struct BumpClassifier {
    shows: Vec<ShowKeys>,
}

impl BumpClassifier {
    pub fn new(shows: Vec<ShowKeys>) -> Self {
        Self { shows }
    }

    /// Which shows does this bump reference? Empty set = generic.
    pub fn classify(&self, bump: &MediaItem) -> HashSet<String> {
        let name = bump
            .path
            .file_stem()
            .map(|s| normalize(&s.to_string_lossy()))
            .unwrap_or_default();
        let mut out = HashSet::new();
        for show in &self.shows {
            let hit = show
                .substrings
                .iter()
                .any(|k| token_boundary_contains(&name, k))
                || show
                    .tokens
                    .iter()
                    .any(|k| token_boundary_contains(&name, k));
            if hit {
                out.insert(show.key.clone());
            }
        }
        out
    }

    /// Classify a whole pool once (index-aligned with `bumps`)
    pub fn classify_all(&self, bumps: &[&MediaItem]) -> Vec<HashSet<String>> {
        bumps.iter().map(|b| self.classify(b)).collect()
    }
}

/// Pick the bump for the junction between `prev_show` and `next_show`.
///
/// Eligibility (hard rule): a bump's affinities must be a subset of
/// {prev, next} — generic bumps (empty set) always qualify. Preference:
/// next-affine ("up next"), then prev-affine, then generic. Within the
/// winning tier the caller's deterministic index (`seed`) selects.
/// Returns an index into `bumps`, or None if nothing is eligible.
pub fn pick_affine_bump(
    affinities: &[HashSet<String>],
    prev_show: Option<&str>,
    next_show: Option<&str>,
    seed: u64,
) -> Option<usize> {
    let allowed: HashSet<&str> = prev_show.iter().chain(next_show.iter()).copied().collect();

    let mut next_tier: Vec<usize> = Vec::new();
    let mut prev_tier: Vec<usize> = Vec::new();
    let mut generic: Vec<usize> = Vec::new();

    for (i, aff) in affinities.iter().enumerate() {
        if aff.is_empty() {
            generic.push(i);
            continue;
        }
        // HARD RULE: any reference outside {prev, next} disqualifies
        if !aff.iter().all(|a| allowed.contains(a.as_str())) {
            continue;
        }
        if next_show.is_some_and(|n| aff.contains(n)) {
            next_tier.push(i);
        } else if prev_show.is_some_and(|p| aff.contains(p)) {
            prev_tier.push(i);
        }
    }

    let tier = if !next_tier.is_empty() {
        next_tier
    } else if !prev_tier.is_empty() {
        prev_tier
    } else {
        generic
    };
    if tier.is_empty() {
        return None;
    }
    Some(tier[(seed as usize) % tier.len()])
}

/// Build the show-identity corpus for a channel: top-level directory names
/// under each media source (the library's real shows — catches references to
/// shows that aren't scheduled, e.g. a Boondocks bump), plus configured
/// aliases keyed by normalized show name.
pub fn build_show_corpus(
    library: &[&MediaItem],
    source_roots: &[std::path::PathBuf],
    aliases: &HashMap<String, Vec<String>>,
) -> Vec<ShowKeys> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in library {
        let Some(root) = source_roots
            .iter()
            .filter(|r| item.path.starts_with(r))
            .max_by_key(|r| r.components().count())
        else {
            continue;
        };
        let Ok(rel) = item.path.strip_prefix(root) else {
            continue;
        };
        // Files sitting directly in the root have no show directory — their
        // filenames would flood the corpus with garbage identities.
        if rel.components().count() < 2 {
            continue;
        }
        let Some(top) = rel.components().next() else {
            continue;
        };
        let raw = top.as_os_str().to_string_lossy().to_string();
        let norm_key = strip_article(&normalize(&raw)).to_string();
        if norm_key.is_empty()
            || KEY_STOPLIST.contains(&norm_key.as_str())
            || !seen.insert(norm_key.clone())
        {
            continue;
        }
        let empty = Vec::new();
        let alias_list = aliases
            .get(&norm_key)
            .or_else(|| aliases.get(&normalize(&raw)))
            .unwrap_or(&empty);
        out.push(show_keys(&raw, alias_list));
    }
    out
}

/// The show key of a media item relative to its channel's sources
pub fn show_key_of(item: &MediaItem, source_roots: &[std::path::PathBuf]) -> Option<String> {
    let root = source_roots
        .iter()
        .filter(|r| item.path.starts_with(r))
        .max_by_key(|r| r.components().count())?;
    let rel = item.path.strip_prefix(root).ok()?;
    // A loose file directly under the root has no show-directory identity
    if rel.components().count() < 2 {
        return None;
    }
    let top = rel.components().next()?;
    let norm = normalize(&top.as_os_str().to_string_lossy());
    let stripped = strip_article(&norm);
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::types::{MediaId, MediaType};
    use chrono::Duration;
    use std::path::PathBuf;

    fn bump(name: &str) -> MediaItem {
        MediaItem::new(
            MediaId::new(name),
            PathBuf::from(format!("/bumps/{}", name)),
            Duration::seconds(15),
            MediaType::Video,
        )
    }

    fn corpus() -> Vec<ShowKeys> {
        vec![
            show_keys("The Boondocks", &[]),
            show_keys("Space Ghost - Coast to Coast", &[]),
            show_keys("ATHF", &["aqua-teen-hunger-force".to_string()]),
            show_keys("Aria The Animation", &[]),
        ]
    }

    #[test]
    fn test_classify_show_references() {
        let c = BumpClassifier::new(corpus());

        // Direct name reference (article stripped on the show side)
        let b = bump("The_Boondocks_Granddad_Bump.mp4");
        assert!(c.classify(&b).contains("boondocks"));

        // Partial official name: "space-ghost" is NOT the full key —
        // classified via the acronym? No: sgc2c absent, and "space-ghost"
        // is a prefix of "space-ghost-coast-to-coast", not a key. This is
        // what aliases are for; without one it stays unmatched:
        let b = bump("Space_Ghost_Returns.mp4");
        assert!(!c.classify(&b).contains("space-ghost-coast-to-coast"));

        // Acronym with to→2
        let b = bump("SGC2C_Tonight.mp4");
        assert!(c.classify(&b).contains("space-ghost-coast-to-coast"));

        // Short-name show via whole-token key
        let b = bump("ATHF_Meatwad_Dance.mp4");
        assert!(c.classify(&b).contains("athf"));
        // Alias substring
        let b = bump("Aqua_Teen_Hunger_Force_Next.mp4");
        assert!(c.classify(&b).contains("athf"));

        // Min-length guard: "aria" (4 chars) must NOT substring-match…
        let b = bump("Variant_Stars_Bump.mp4");
        assert!(c.classify(&b).is_empty());
        // …and a generic bump is generic
        let b = bump("100_Best_First_Lines.mp4");
        assert!(c.classify(&b).is_empty());
    }

    #[test]
    fn test_adjacency_hard_rule_and_preference() {
        let c = BumpClassifier::new(corpus());
        let pool = vec![
            bump("The_Boondocks_Up_Next.mp4"), // 0: boondocks-affine
            bump("SGC2C_Coming_Up.mp4"),       // 1: space-ghost-affine
            bump("ATHF_Later.mp4"),            // 2: athf-affine
            bump("Generic_Viewer_Bump.mp4"),   // 3: generic
        ];
        let refs: Vec<&MediaItem> = pool.iter().collect();
        let aff = c.classify_all(&refs);

        // Between ATHF (prev) and Space Ghost (next):
        // next-affine tier wins → the SGC2C bump
        let picked = pick_affine_bump(&aff, Some("athf"), Some("space-ghost-coast-to-coast"), 0);
        assert_eq!(picked, Some(1));

        // The Boondocks bump must NEVER appear at this junction, for any seed
        for seed in 0..20 {
            let p = pick_affine_bump(&aff, Some("athf"), Some("space-ghost-coast-to-coast"), seed)
                .unwrap();
            assert_ne!(p, 0, "hard rule violated: wrong-show bump picked");
        }

        // No next-affine available → prev-affine tier
        let aff2 = c.classify_all(&[&pool[0], &pool[2], &pool[3]]);
        let picked = pick_affine_bump(&aff2, Some("athf"), Some("boondocks"), 0);
        // next tier: boondocks bump (idx 0). prev tier: athf (idx 1).
        assert_eq!(picked, Some(0));

        // Only generic eligible when neither matches
        let picked = pick_affine_bump(&aff, Some("aria-the-animation"), Some("cowboy-bebop"), 7);
        assert_eq!(picked, Some(3));
    }

    #[test]
    fn test_show_key_of_strips_root_and_article() {
        let roots = vec![PathBuf::from("/mnt/media1/shows")];
        let item = MediaItem::new(
            MediaId::new("x"),
            PathBuf::from("/mnt/media1/shows/The Venture Bros/S1/ep1.mkv"),
            Duration::seconds(1),
            MediaType::Episode,
        );
        assert_eq!(show_key_of(&item, &roots), Some("venture-bros".into()));
    }
}
