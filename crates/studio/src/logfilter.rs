//! Pure server-log filtering for the Log view.

/// Filter `text` lines: case-insensitive substring `needle` (empty keeps
/// every line), plus an optional `level` that the line must contain
/// (compared case-insensitively).
pub fn filter_lines<'a>(text: &'a str, needle: &str, level: Option<&str>) -> Vec<&'a str> {
    let needle = needle.to_lowercase();
    let level = level.map(str::to_lowercase);
    text.lines()
        .filter(|line| needle.is_empty() || line.to_lowercase().contains(&needle))
        .filter(|line| match level.as_deref() {
            Some(level) if !level.is_empty() => line.to_lowercase().contains(level),
            _ => true,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "INFO boot\nWARN slow\nERROR boom\nINFO done";

    #[test]
    fn empty_needle_returns_all() {
        assert_eq!(filter_lines(SAMPLE, "", None).len(), 4);
    }

    #[test]
    fn case_insensitive_match() {
        assert_eq!(filter_lines(SAMPLE, "boom", None), vec!["ERROR boom"]);
        assert_eq!(filter_lines(SAMPLE, "info", None).len(), 2);
    }

    #[test]
    fn level_filter_excludes_other_levels() {
        assert_eq!(filter_lines(SAMPLE, "", Some("error")), vec!["ERROR boom"]);
        assert_eq!(filter_lines(SAMPLE, "", Some("warn")), vec!["WARN slow"]);
    }
}
