//! Subtitle choice: the track that a channel's subtitle language means.
//!
//! A file says what its subtitle tracks are in three places, and releases
//! fill them in unevenly: language label, title and line count. All three
//! are read here, so that a viewer gets dialogue in the wanted language, not
//! the track that translates signs and songs alone.

use std::cmp::Reverse;

use super::streaming::{is_bitmap_subtitle, ProbeStream};

/// Codes that labels and configurations use for a language, and its names in
/// track titles.
const LANGUAGES: &[(&[&str], &[&str])] = &[
    (&["eng", "en"], &["english"]),
    (&["jpn", "ja"], &["japanese", "日本語"]),
    (&["spa", "es"], &["spanish", "español", "castellano"]),
    (&["fre", "fra", "fr"], &["french", "français"]),
    (&["ger", "deu", "de"], &["german", "deutsch"]),
    (&["ita", "it"], &["italian"]),
    (&["por", "pt"], &["portuguese", "português"]),
    (&["rus", "ru"], &["russian", "русский"]),
    (&["ara", "ar"], &["arabic", "العربية"]),
    (&["chi", "zho", "zh"], &["chinese", "中文"]),
    (&["kor", "ko"], &["korean", "한국어"]),
    (&["dut", "nld", "nl"], &["dutch", "nederlands"]),
    (&["pol", "pl"], &["polish", "polski"]),
];

/// What a track has in it, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Content {
    Dialogue,
    /// Dialogue as spoken in a dub, or for the hard of hearing.
    Captions,
    /// Signs, songs or forced lines alone.
    Partial,
}

fn tag<'a>(stream: &'a ProbeStream, name: &str) -> &'a str {
    stream.tags.get(name).map(String::as_str).unwrap_or("")
}

fn same_language(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
        || LANGUAGES.iter().any(|(codes, _)| {
            [a, b]
                .iter()
                .all(|x| codes.iter().any(|c| c.eq_ignore_ascii_case(x)))
        })
}

fn is_labelled(language: &str) -> bool {
    !matches!(language, "" | "und" | "mul" | "mis" | "zxx")
}

fn words(title: &str) -> Vec<&str> {
    title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Languages that a lower-case title names, as rows of [`LANGUAGES`].
fn named_languages(title: &str) -> Vec<&'static [&'static str]> {
    LANGUAGES
        .iter()
        .filter(|(codes, names)| {
            names.iter().any(|n| title.contains(n))
                || words(title)
                    .iter()
                    .any(|w| w.len() == 3 && codes.contains(w))
        })
        .map(|(codes, _)| *codes)
        .collect()
}

/// How surely a track is in `wanted`: 0 by its label, 1 by its title, 2 for a
/// track that says nothing. None when it says another language.
fn language_rank(stream: &ProbeStream, wanted: &str) -> Option<u8> {
    let label = tag(stream, "language");
    if same_language(label, wanted) {
        return Some(0);
    }
    let named = named_languages(&tag(stream, "title").to_lowercase());
    if named
        .iter()
        .any(|codes| codes.iter().any(|c| c.eq_ignore_ascii_case(wanted)))
    {
        return Some(1);
    }
    (!is_labelled(label) && named.is_empty()).then_some(2)
}

fn says_full(title: &str) -> bool {
    title.contains("full") || title.contains("dialog")
}

fn flag(stream: &ProbeStream, name: &str) -> bool {
    stream.disposition.get(name).is_some_and(|v| *v != 0)
}

fn is_commentary(stream: &ProbeStream) -> bool {
    flag(stream, "comment") || tag(stream, "title").to_lowercase().contains("comment")
}

/// What a track's title and flags say that it has.
fn content(stream: &ProbeStream) -> Content {
    let title = tag(stream, "title").to_lowercase();
    let words = words(&title);
    let has = |w: &str| words.contains(&w);
    let partial = ["sign", "song", "forced", "lyric", "karaoke"]
        .iter()
        .any(|w| title.contains(w))
        || (has("op") && has("ed"))
        || words.windows(2).any(|w| w == ["s", "s"]);
    if partial && !says_full(&title) {
        Content::Partial
    } else if title.contains("closed caption")
        || ["cc", "sdh", "dub"].iter().any(|w| has(w))
        || flag(stream, "hearing_impaired")
    {
        Content::Captions
    } else {
        Content::Dialogue
    }
}

/// Lines in a track, where its file's statistics say so. PGS has a second
/// event for each line, which clears it.
pub(crate) fn line_count(stream: &ProbeStream) -> Option<u64> {
    let events: u64 = stream
        .tags
        .iter()
        .find(|(name, _)| name.to_uppercase().starts_with("NUMBER_OF_FRAMES"))
        .and_then(|(_, v)| v.parse().ok())?;
    Some(match stream.codec_name.as_deref() {
        Some("hdmv_pgs_subtitle") => events / 2,
        _ => events,
    })
}

/// Subtitle track for `wanted`, as its absolute stream index and codec.
/// `spoken` is the language of the audio that plays with it.
///
/// Dialogue goes before signs alone, a track labelled with `wanted` before one
/// that only says so in its title or says nothing, and text before bitmap.
/// A track that says nothing is not guessed at where the audio is in `wanted`
/// already.
pub(crate) fn find_subtitle_stream(
    streams: &[ProbeStream],
    wanted: &str,
    spoken: Option<&str>,
) -> Option<(usize, String)> {
    let tracks: Vec<&ProbeStream> = streams
        .iter()
        .filter(|s| s.codec_type == "subtitle" && !is_commentary(s))
        .collect();
    let understood = spoken.is_some_and(|l| same_language(l, wanted));
    let mut candidates: Vec<(u8, &ProbeStream)> = tracks
        .iter()
        .filter_map(|s| language_rank(s, wanted).map(|rank| (rank, *s)))
        .filter(|(rank, _)| *rank < 2 || !understood)
        .collect();

    // Some files have the audio's label on every track. A text track labelled
    // that way is a translation more often than a transcript.
    if candidates.is_empty() {
        candidates = tracks
            .iter()
            .filter(|s| {
                spoken.is_some_and(|l| same_language(l, tag(s, "language")))
                    && !is_bitmap_subtitle(s.codec_name.as_deref().unwrap_or(""))
                    && named_languages(&tag(s, "title").to_lowercase()).is_empty()
            })
            .map(|s| (3, *s))
            .collect();
    }

    // Two tracks with no titles: the one with a fraction of the other's lines
    // has the signs.
    let most_lines = candidates
        .iter()
        .filter(|(_, s)| content(s) != Content::Partial)
        .filter_map(|(_, s)| line_count(s))
        .max()
        .unwrap_or(0);

    candidates
        .into_iter()
        .min_by_key(|(rank, s)| {
            let full = says_full(&tag(s, "title").to_lowercase());
            let lines = line_count(s);
            let content = match content(s) {
                Content::Partial => Content::Partial,
                _ if !full && lines.is_some_and(|n| n * 3 < most_lines) => Content::Partial,
                other => other,
            };
            let partial = content == Content::Partial;
            (
                partial,
                *rank,
                content,
                is_bitmap_subtitle(s.codec_name.as_deref().unwrap_or("")),
                !full,
                Reverse(if partial { lines.unwrap_or(0) } else { 0 }),
                s.index,
            )
        })
        .map(|(_, s)| (s.index, s.codec_name.clone().unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PGS: &str = "hdmv_pgs_subtitle";

    /// Track from (codec, language, title, lines).
    fn track(
        index: usize,
        (codec, language, title, lines): (&str, &str, &str, u64),
    ) -> ProbeStream {
        let tags = [
            ("language", language.to_string()),
            ("title", title.to_string()),
            ("NUMBER_OF_FRAMES-eng", lines.to_string()),
        ];
        ProbeStream {
            index,
            codec_type: "subtitle".into(),
            codec_name: Some(codec.into()),
            pix_fmt: None,
            color_transfer: None,
            height: None,
            channels: None,
            tags: tags
                .into_iter()
                .filter(|(_, v)| !v.is_empty() && v != "0")
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
            disposition: Default::default(),
        }
    }

    /// Index among `tracks` of the pick for English beside Japanese audio.
    fn pick(tracks: &[(&str, &str, &str, u64)]) -> Option<usize> {
        let streams: Vec<_> = tracks
            .iter()
            .enumerate()
            .map(|(i, t)| track(i, *t))
            .collect();
        find_subtitle_stream(&streams, "eng", Some("jpn")).map(|(i, _)| i)
    }

    #[test]
    fn text_goes_before_bitmap() {
        assert_eq!(pick(&[(PGS, "eng", "", 0), ("ass", "eng", "", 0)]), Some(1));
        assert_eq!(pick(&[(PGS, "eng", "", 0)]), Some(0));
    }

    #[test]
    fn dialogue_goes_before_signs_in_bitmap_and_text() {
        for codec in [PGS, "dvd_subtitle", "ass"] {
            assert_eq!(
                pick(&[
                    (codec, "eng", "Signs & Songs", 0),
                    (codec, "eng", "Dialogue", 0)
                ]),
                Some(1)
            );
            assert_eq!(
                pick(&[(codec, "eng", "OP/ED", 0), (codec, "eng", "", 0)]),
                Some(1)
            );
        }
        // Signs as text, dialogue as bitmap
        assert_eq!(
            pick(&[
                ("ass", "eng", "English Signs", 4),
                ("dvd_subtitle", "eng", "", 304)
            ]),
            Some(1)
        );
        // A full track may name its signs too
        assert_eq!(
            pick(&[
                ("ass", "eng", "Signs", 0),
                ("ass", "eng", "Dialogue, signs and songs", 0)
            ]),
            Some(1)
        );
        // Signs alone are better than nothing
        assert_eq!(pick(&[("ass", "eng", "Signs", 0)]), Some(0));
    }

    #[test]
    fn line_counts_tell_untitled_tracks_apart() {
        assert_eq!(
            pick(&[("ass", "eng", "", 59), ("ass", "eng", "", 452)]),
            Some(1)
        );
        // Styles of one script differ in lines, and its first track stays
        assert_eq!(
            pick(&[("ass", "eng", "", 300), ("ass", "eng", "", 452)]),
            Some(0)
        );
        // A heavily typeset signs track has more lines than dialogue
        assert_eq!(
            pick(&[("ass", "eng", "Signs", 5000), ("ass", "eng", "", 400)]),
            Some(1)
        );
    }

    #[test]
    fn captions_of_a_dub_go_after_a_translation() {
        assert_eq!(
            pick(&[
                ("ass", "eng", "Signs & Songs (Dub)", 33),
                ("ass", "eng", "Closed Captions (Dub)", 448),
                ("ass", "eng", "Translation", 500),
            ]),
            Some(2)
        );
        assert_eq!(
            pick(&[("ass", "eng", "Signs", 33), ("ass", "eng", "SDH", 448)]),
            Some(1)
        );
    }

    #[test]
    fn commentary_is_never_picked() {
        assert_eq!(pick(&[("ass", "eng", "Director's Commentary", 900)]), None);
        let mut flagged = track(0, ("ass", "eng", "", 900));
        flagged.disposition.insert("comment".into(), 1);
        assert_eq!(find_subtitle_stream(&[flagged], "eng", None), None);
    }

    #[test]
    fn unlabelled_tracks_are_used() {
        assert_eq!(pick(&[("ass", "", "", 0)]), Some(0));
        assert_eq!(pick(&[("ass", "und", "", 0)]), Some(0));
        // Titles name the languages
        assert_eq!(
            pick(&[("ass", "", "Deutsch", 0), ("ass", "", "English(US)", 0)]),
            Some(1)
        );
        assert_eq!(pick(&[("ass", "", "Deutsch", 0)]), None);
        // A label goes before none, and full dialogue before both
        assert_eq!(pick(&[("ass", "", "", 0), ("ass", "eng", "", 0)]), Some(1));
        assert_eq!(
            pick(&[("ass", "", "Full", 0), ("ass", "eng", "Signs", 0)]),
            Some(0)
        );
    }

    #[test]
    fn nothing_is_guessed_for_audio_in_the_wanted_language() {
        let unlabelled = [track(0, ("ass", "", "", 0))];
        assert!(find_subtitle_stream(&unlabelled, "eng", Some("eng")).is_none());
        assert!(find_subtitle_stream(&unlabelled, "eng", None).is_some());
        let labelled = [track(0, ("ass", "eng", "", 0))];
        assert!(find_subtitle_stream(&labelled, "eng", Some("eng")).is_some());
    }

    #[test]
    fn wrong_labels_are_read_past() {
        // The title says English
        assert_eq!(pick(&[("ass", "jpn", "English Subs", 0)]), Some(0));
        // The audio's label on a text track
        assert_eq!(pick(&[("subrip", "jpn", "", 330)]), Some(0));
        // A transcript: bitmap, or named as one
        assert_eq!(pick(&[(PGS, "jpn", "", 0)]), None);
        assert_eq!(pick(&[("ass", "jpn", "Japanese", 0)]), None);
        // Another language than the audio's
        assert_eq!(pick(&[("subrip", "rus", "", 196)]), None);
    }

    #[test]
    fn code_variants_name_one_language() {
        let streams = [track(0, ("ass", "ger", "", 0))];
        assert!(find_subtitle_stream(&streams, "deu", None).is_some());
        assert!(find_subtitle_stream(&streams, "de", None).is_some());
        assert!(find_subtitle_stream(&streams, "xyz", None).is_none());
    }
}
