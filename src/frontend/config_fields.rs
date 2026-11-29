//! Text forms of Channel Builder values (#317): how each field's text is
//! read into the configuration and written back.

use crate::core::media::MediaSource;
use chrono::{Duration, NaiveTime};
use std::path::PathBuf;

/// Block length as text: "auto", or minutes such as "30m".
pub fn block_text(block: Option<Duration>) -> String {
    block
        .map(|d| format!("{}m", d.num_minutes()))
        .unwrap_or_else(|| "auto".into())
}

/// Reads a block length. `Ok(None)` is auto, which an empty field means too.
/// `Err` is text that is neither.
pub fn parse_block(text: &str) -> Result<Option<Duration>, ()> {
    let text = text.trim();
    if text.is_empty() || text.eq_ignore_ascii_case("auto") {
        return Ok(None);
    }
    text.strip_suffix('m')
        .unwrap_or(text)
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|minutes| *minutes > 0)
        .map(|minutes| Some(Duration::minutes(minutes)))
        .ok_or(())
}

/// Sign-on time as text: "07:00", or empty for midnight.
pub fn sign_on_text(time: Option<NaiveTime>) -> String {
    time.map(|t| t.format("%H:%M").to_string())
        .unwrap_or_default()
}

/// Reads a sign-on time. `Ok(None)` is an empty field.
pub fn parse_sign_on(text: &str) -> Result<Option<NaiveTime>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    NaiveTime::parse_from_str(text, "%H:%M")
        .map(Some)
        .map_err(|_| ())
}

/// One day's slugs as text, separated by single spaces.
pub fn slugs_text(slugs: &[String]) -> String {
    slugs.join(" ")
}

/// Reads slugs separated by any white space.
pub fn parse_slugs(text: &str) -> Vec<String> {
    text.split_whitespace().map(String::from).collect()
}

/// A path field as text. Empty means none.
pub fn parse_path(text: &str) -> Option<PathBuf> {
    let text = text.trim();
    (!text.is_empty()).then(|| PathBuf::from(text))
}

/// A whole number of at least 1, or `fallback` for anything else.
pub fn parse_count(text: &str, fallback: u32) -> (u32, bool) {
    match text.trim().parse::<u32>() {
        Ok(n) if n > 0 => (n, true),
        _ => (fallback, false),
    }
}

/// A coordinate as text. Empty means not set.
pub fn coordinate_text(value: Option<f64>) -> String {
    value.map(|v| v.to_string()).unwrap_or_default()
}

/// Reads a coordinate. `Ok(None)` is an empty field.
pub fn parse_coordinate(text: &str) -> Result<Option<f64>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(Some)
        .ok_or(())
}

/// Sources as editable text: one path a line, with "!text" lines beneath a
/// path for its excludes.
pub fn sources_text(sources: &[MediaSource]) -> String {
    let mut out = String::new();
    for source in sources {
        out.push_str(&source.path.to_string_lossy());
        out.push('\n');
        for exclude in &source.exclude {
            out.push('!');
            out.push_str(exclude);
            out.push('\n');
        }
    }
    out
}

/// Reads that text back. A path that `before` already had keeps that
/// source's other settings (`recursive`, `patterns`); its excludes come
/// from the text.
pub fn parse_sources(text: &str, before: &[MediaSource]) -> Vec<MediaSource> {
    let mut unused: Vec<&MediaSource> = before.iter().collect();
    let mut out: Vec<MediaSource> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(exclude) = line.strip_prefix('!') {
            let exclude = exclude.trim();
            if let (Some(last), false) = (out.last_mut(), exclude.is_empty()) {
                last.exclude.push(exclude.to_string());
            }
            continue;
        }
        let path = PathBuf::from(line);
        let mut source = match unused.iter().position(|s| s.path == path) {
            Some(at) => unused.remove(at).clone(),
            None => MediaSource::new(path.clone()),
        };
        // Paths compare by their parts, so "/media/" finds "/media". The
        // text has to come back as it was typed, trailing slash included.
        source.path = path;
        source.exclude.clear();
        out.push(source);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_block_reads_auto_minutes_and_refuses_the_rest() {
        assert_eq!(parse_block(""), Ok(None));
        assert_eq!(parse_block(" Auto "), Ok(None));
        assert_eq!(parse_block("30m"), Ok(Some(Duration::minutes(30))));
        assert_eq!(parse_block("30"), Ok(Some(Duration::minutes(30))));
        assert_eq!(parse_block("0m"), Err(()));
        assert_eq!(parse_block("half an hour"), Err(()));
        assert_eq!(block_text(Some(Duration::minutes(30))), "30m");
        assert_eq!(block_text(None), "auto");
    }

    #[test]
    fn test_sign_on_reads_a_time_or_nothing() {
        assert_eq!(parse_sign_on(""), Ok(None));
        assert_eq!(parse_sign_on("07:00"), Ok(NaiveTime::from_hms_opt(7, 0, 0)));
        assert_eq!(parse_sign_on("0"), Err(()));
        assert_eq!(sign_on_text(NaiveTime::from_hms_opt(7, 0, 0)), "07:00");
    }

    #[test]
    fn test_slugs_split_on_any_white_space() {
        assert_eq!(
            parse_slugs("some-show  other-show\n"),
            ["some-show", "other-show"]
        );
        assert_eq!(slugs_text(&parse_slugs("some-show ")), "some-show");
    }

    #[test]
    fn test_count_and_coordinate() {
        assert_eq!(parse_count("20", 15), (20, true));
        assert_eq!(parse_count("", 15), (15, false));
        assert_eq!(parse_count("0", 15), (15, false));
        assert_eq!(parse_coordinate("-12.5"), Ok(Some(-12.5)));
        assert_eq!(parse_coordinate("-"), Err(()));
        assert_eq!(parse_coordinate(""), Ok(None));
        assert_eq!(coordinate_text(Some(51.48)), "51.48");
    }

    #[test]
    fn test_sources_keep_other_settings_of_a_path_that_stays() {
        let mut shows = MediaSource::new(PathBuf::from("/media/shows"));
        shows.recursive = false;
        shows.patterns = vec!["*.mkv".into()];
        shows.exclude = vec!["Reboot".into()];
        let before = vec![shows, MediaSource::new(PathBuf::from("/media/films"))];
        assert_eq!(
            sources_text(&before),
            "/media/shows\n!Reboot\n/media/films\n"
        );

        // One exclude added, one path added, a path with a space in it.
        let after = parse_sources(
            "/media/shows\n!Reboot\n!Special\n/media/films\n/media/My Shows\n",
            &before,
        );
        assert_eq!(after.len(), 3);
        assert!(!after[0].recursive);
        assert_eq!(after[0].patterns, vec!["*.mkv"]);
        assert_eq!(after[0].exclude, vec!["Reboot", "Special"]);
        assert_eq!(after[2].path, PathBuf::from("/media/My Shows"));
        assert!(after[2].recursive);
    }

    #[test]
    fn test_sources_text_never_depends_on_what_was_there_before() {
        // The field compares the text of a fresh read with the text of the
        // configuration. Both must agree, whatever the sources were before.
        let before = vec![MediaSource::new(PathBuf::from("/media"))];
        for typed in [
            "/media/\n",
            "/media/My Shows\n!Reboot\n",
            "/media\n/media\n",
        ] {
            assert_eq!(
                sources_text(&parse_sources(typed, &before)),
                sources_text(&parse_sources(typed, &[])),
                "typed {typed:?}"
            );
        }
        assert_eq!(
            sources_text(&parse_sources("/media/", &before)),
            "/media/\n"
        );
    }

    #[test]
    fn test_sources_text_survives_typing_states() {
        // A trailing space or an empty "!" line is how typing looks midway:
        // it must read as what is already there.
        let before = vec![MediaSource::new(PathBuf::from("/media/shows"))];
        let midway = parse_sources("/media/shows \n!\n", &before);
        assert_eq!(sources_text(&midway), sources_text(&before));
    }
}
