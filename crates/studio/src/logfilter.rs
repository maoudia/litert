//! Turns raw `litert-lm serve` output into readable log entries, and filters
//! them. UI-agnostic.

/// Ordered by severity, so a filter means "this level and above".
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::Trace => "TRACE",
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Local time of the line, or of the nearest stamped one.
    pub at: Option<DateTime>,
    /// The server printed `at` on this line; otherwise it is borrowed.
    pub exact: bool,
    /// The line as the server wrote it.
    pub raw: String,
    pub level: Level,
    /// One readable line.
    pub message: String,
    /// The full original text when `message` shortens it.
    pub detail: Option<String>,
}

use jiff::civil::DateTime;

/// `[22/Dec/2026 22:05:23] rest` → `("22/Dec/2026 22:05:23", "rest")`.
fn access_stamp(line: &str) -> Option<(&str, &str)> {
    let (_, after) = line.split_once(" - - [")?;
    after.split_once("] ")
}

/// `2026-12-22 22:05:35.344 python[1:2] rest` → the time and `"rest"`.
fn system_stamp(line: &str) -> Option<(DateTime, &str)> {
    let mut words = line.splitn(4, ' ');
    let (date, time, _process, rest) = (words.next()?, words.next()?, words.next()?, words.next()?);
    let stamp = format!("{date} {}", time.get(..8)?);
    Some((DateTime::strptime("%Y-%m-%d %H:%M:%S", stamp).ok()?, rest))
}

/// The server joins nested native errors with a `?` marker; the last is the cause.
fn root_cause(message: &str) -> Option<String> {
    let (head, _) = message.split_once(": LiteRtLmError(")?;
    let cause = message
        .rsplit("? ")
        .next()?
        .trim_end_matches(['\'', ')', '"']);
    Some(format!("{head}: {cause}"))
}

fn parse_line(line: &str) -> Entry {
    let mut entry = Entry {
        at: None,
        exact: false,
        raw: line.to_string(),
        level: Level::Info,
        message: line.to_string(),
        detail: None,
    };
    if let Some((time, rest)) = access_stamp(line) {
        entry.at = DateTime::strptime("%d/%b/%Y %H:%M:%S", time).ok();
        entry.exact = entry.at.is_some();
        entry.message = rest.to_string();
        if let Some(request) = rest.strip_prefix('"')
            && let Some((request, status)) = request.split_once("\" ")
        {
            let status: u16 = status
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            entry.level = match status {
                500.. => Level::Error,
                400.. => Level::Warn,
                _ => Level::Info,
            };
            let request = request.trim_end_matches(" HTTP/1.1");
            entry.message = format!("{request} → {status}");
            // The app asks this every two seconds.
            if entry.message == "GET /v1/models → 200" {
                entry.level = Level::Trace;
            }
        } else if let Some(error) = rest.strip_prefix("code ") {
            entry.level = Level::Error;
            let text = error.split_once("message ").map_or(error, |(_, m)| m);
            entry.message = root_cause(text).unwrap_or_else(|| text.to_string());
            entry.detail = Some(text.replace("\\\\n", "\n").replace("\\n", "\n"));
        }
        return entry;
    }
    if let Some((time, rest)) = system_stamp(line) {
        (entry.at, entry.exact) = (Some(time), true);
        entry.message = rest.to_string();
    } else if let Some(path) = line.strip_prefix("Initializing engine for model: ") {
        let id = path.rsplit('/').nth(1).unwrap_or(path);
        entry.message = format!("Loading model {id}");
        entry.detail = Some(path.to_string());
    }
    let lower = entry.message.to_lowercase();
    // `DEBUG:root:…` or `[TRACE]`: only the upper-case tag counts, so words
    // such as "stack trace" do not hide a line.
    let tagged = |tag: &str| {
        entry
            .message
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word == tag)
    };
    if lower.contains("error") || lower.contains("no such file") || lower.starts_with("traceback") {
        entry.level = Level::Error;
    } else if lower.contains("warn") {
        entry.level = Level::Warn;
    } else if tagged("DEBUG") {
        entry.level = Level::Debug;
    } else if tagged("TRACE") {
        entry.level = Level::Trace;
    }
    entry
}

/// Every line of the log, oldest first. A line without a time borrows the
/// next one printed (it led up to it), or the last one before it.
pub fn parse(text: &str) -> Vec<Entry> {
    let mut all: Vec<Entry> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(parse_line)
        .collect();
    let mut next = None;
    for entry in all.iter_mut().rev() {
        if entry.exact {
            next = entry.at;
        } else {
            entry.at = next;
        }
    }
    let mut last = None;
    for entry in &mut all {
        entry.at = entry.at.or(last);
        last = entry.at;
    }
    all
}

impl Entry {
    /// Search like a log tool: every word must appear (in the message, the
    /// detail, the level or the date), and `-word` must not.
    pub fn matches(&self, query: &str) -> bool {
        let text = format!(
            "{} {} {} {}",
            self.message,
            self.detail.as_deref().unwrap_or_default(),
            self.level.label(),
            self.at.map(|at| at.date().to_string()).unwrap_or_default(),
        )
        .to_lowercase();
        query
            .to_lowercase()
            .split_whitespace()
            .all(|word| match word.strip_prefix('-') {
                Some(not) if !not.is_empty() => !text.contains(not),
                _ => text.contains(word),
            })
    }

    /// `23 Dec 2026 16:16:50 CET`, with `≈` for a borrowed time.
    pub fn stamp(&self, zone: &jiff::tz::TimeZone) -> String {
        let Some(at) = self.at else {
            return String::new();
        };
        let mark = if self.exact { "" } else { "≈ " };
        let text = at.to_zoned(zone.clone()).map_or_else(
            |_| at.to_string(),
            |at| at.strftime("%d %b %Y %H:%M:%S %Z").to_string(),
        );
        format!("{mark}{text}")
    }
}

/// Entries at `min` severity or above matching `query`.
pub fn entries(text: &str, query: &str, min: Level) -> Vec<Entry> {
    parse(text)
        .into_iter()
        .filter(|e| e.level >= min && e.matches(query))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_finds_a_line_without_detail() {
        assert_eq!(entries("model loaded", "loaded", Level::Trace).len(), 1);
    }

    #[test]
    fn levels_come_from_the_words_and_the_status() {
        let one = |line: &str| parse_line(line);
        let at = |rest: &str| format!("127.0.0.1 - - [22/Dec/2026 22:02:53] {rest}");
        assert_eq!(one(&at("\"GET /x HTTP/1.1\" 404 -")).level, Level::Warn);
        assert_eq!(one(&at("\"GET /x HTTP/1.1\" 399 -")).level, Level::Info);
        assert_eq!(one(&at("\"GET /x HTTP/1.1\" 500 -")).level, Level::Error);
        assert_eq!(one(&at("something else")).message, "something else");
        let stamped = one("2026-12-22 23:21:06.048 python[1:2] a Warning here");
        assert_eq!((stamped.level, stamped.exact), (Level::Warn, true));
        for line in [
            "No such file",
            "Traceback (most recent call last):",
            "an ERROR",
        ] {
            assert_eq!(one(line).level, Level::Error, "{line}");
        }
        assert_eq!(one("all good").level, Level::Info);
        assert_eq!(
            one(&at("code 400, message Bad request")).message,
            "Bad request"
        );
        assert_eq!(one("DEBUG:root:x").level, Level::Debug);
        assert_eq!(one("[TRACE] x").level, Level::Trace);
        assert_eq!(one("see the stack trace and debug it").level, Level::Info);
        assert_eq!(one("DEBUG: an error").level, Level::Error);
        let labels = [
            Level::Trace,
            Level::Debug,
            Level::Info,
            Level::Warn,
            Level::Error,
        ];
        assert!(labels.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(
            labels.map(Level::label),
            ["TRACE", "DEBUG", "INFO", "WARN", "ERROR"]
        );
        let load = one("Initializing engine for model: /m/gemma/model.litertlm");
        assert_eq!(load.message, "Loading model gemma");
        assert_eq!(load.detail.as_deref(), Some("/m/gemma/model.litertlm"));
    }

    const SAMPLE: &str = r#"127.0.0.1 - - [22/Dec/2026 22:02:40] "GET /v1/models HTTP/1.1" 200 -
Initializing engine for model: /h/.litert-lm/models/gemma/model.litertlm
127.0.0.1 - - [22/Dec/2026 22:02:53] code 500, message Failed to load engine: LiteRtLmError('failed\\n? ERROR: [a.cc:1]\\n? ERROR: [b.h:472]\\n? Signature not found: decode')
127.0.0.1 - - [22/Dec/2026 22:02:53] "POST /v1/chat/completions HTTP/1.1" 500 -
2026-12-22 22:05:35.344 python[61491:23391218] [LiteRT] Deleted folder
"#;

    #[test]
    fn parses_requests_loads_and_native_errors() {
        let all = entries(SAMPLE, "", Level::Info);
        assert_eq!(all.len(), 4, "polling is hidden: {all:?}");
        let traced = entries(SAMPLE, "", Level::Trace);
        assert_eq!((traced.len(), traced[0].level), (5, Level::Trace));
        assert_eq!(all[0].message, "Loading model gemma");
        assert_eq!(
            all[1].message,
            "Failed to load engine: Signature not found: decode"
        );
        let at = |e: &Entry| e.at.unwrap().to_string();
        assert_eq!(
            (at(&all[1]).as_str(), all[1].level),
            ("2026-12-22T22:02:53", Level::Error)
        );
        assert!(all[1].detail.as_ref().unwrap().contains("b.h:472"));
        assert_eq!(all[2].message, "POST /v1/chat/completions → 500");
        assert_eq!(at(&all[3]), "2026-12-22T22:05:35");
        // The load line has no time of its own: it takes the next one.
        assert_eq!((at(&all[0]), all[0].exact), (at(&all[1]), false));
        assert_eq!(all[3].message, "[LiteRT] Deleted folder");
    }

    #[test]
    fn every_line_gets_a_time_and_says_when_it_is_borrowed() {
        let zone = jiff::tz::TimeZone::UTC;
        let text = "a\n2026-12-22 10:00:00.1 p[1] b\nc";
        let all = parse(text);
        let stamps: Vec<String> = all.iter().map(|e| e.stamp(&zone)).collect();
        assert_eq!(
            stamps,
            [
                "≈ 22 Dec 2026 10:00:00 UTC",
                "22 Dec 2026 10:00:00 UTC",
                "≈ 22 Dec 2026 10:00:00 UTC"
            ]
        );
        assert_eq!(parse("alone")[0].stamp(&zone), "");
    }

    #[test]
    fn a_search_takes_several_words_exclusions_levels_and_dates() {
        let found = |query: &str| entries(SAMPLE, query, Level::Info).len();
        assert_eq!(found("post 500"), 1);
        assert_eq!(found("error -post"), 1);
        assert_eq!(found("2026-12-22 warn"), 0);
        assert_eq!(found("2026-12-22 error"), 2);
        assert_eq!(found("-"), 4, "a lone dash is just a dash");
    }

    #[test]
    fn filters_by_level_and_text_including_detail() {
        assert_eq!(entries(SAMPLE, "", Level::Error).len(), 2);
        assert_eq!(entries("warn\nfine\nerror", "", Level::Warn).len(), 2);
        assert_eq!(entries(SAMPLE, "B.H:472", Level::Info).len(), 1);
        assert!(entries(SAMPLE, "nothing", Level::Info).is_empty());
    }

    #[test]
    fn a_time_no_zone_can_hold_is_shown_as_written() {
        let entry = Entry {
            at: Some(jiff::civil::DateTime::MAX),
            exact: true,
            ..parse("x").remove(0)
        };
        let zone = jiff::tz::TimeZone::fixed(jiff::tz::offset(-12));
        assert_eq!(entry.stamp(&zone), jiff::civil::DateTime::MAX.to_string());
    }

    #[test]
    fn a_dash_alone_is_searched_for() {
        let entry = &entries("2026-12-22 10:00:00 INFO a - b", "", Level::Info)[0];
        assert!(entry.matches("-") && entry.matches("-zzz"));
        assert!(!entry.matches("-a"));
    }
}
