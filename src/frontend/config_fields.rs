//! Text forms of Channel Builder values (#317): how each field's text is
//! read into the configuration and written back.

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

/// Excludes as text, one a line.
pub fn excludes_text(excludes: &[String]) -> String {
    excludes.join("\n")
}

/// Reads excludes: one a line, with blank lines and outer spaces dropped.
pub fn parse_excludes(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(String::from)
        .collect()
}

/// One or two sentences on what a channel type does, shown under its choice.
pub fn type_help(template: &str) -> &'static str {
    match template {
        "marathon" => {
            "Marathon plays every program found in its media sources, one after \
             another, around the clock. Nothing else needs setting up."
        }
        "serialized" => {
            "Serialized follows a weekly timetable. Each day lists shows by slug in \
             slot order, and every airing plays that show's next episode."
        }
        _ => "Movies plays films of any length back to back.",
    }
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
    fn test_excludes_are_one_a_line() {
        assert_eq!(parse_excludes(" Reboot \n\nS01E0?\n"), ["Reboot", "S01E0?"]);
        assert_eq!(excludes_text(&parse_excludes("a b\n")), "a b");
    }

    #[test]
    fn test_each_type_has_help() {
        for template in ["marathon", "serialized", "movies"] {
            assert!(type_help(template).len() > 20);
        }
        assert_ne!(type_help("marathon"), type_help("serialized"));
    }
}
