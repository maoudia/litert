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
    /// `HH:MM:SS`, empty when the server printed none.
    pub time: String,
    pub level: Level,
    /// One readable line.
    pub message: String,
    /// The full original text when `message` shortens it.
    pub detail: Option<String>,
}

/// `[22/Dec/2026 22:05:23] rest` → `("22:05:23", "rest")`.
fn access_stamp(line: &str) -> Option<(&str, &str)> {
    let (_, after) = line.split_once(" - - [")?;
    let (stamp, rest) = after.split_once("] ")?;
    Some((stamp.split_whitespace().nth(1)?, rest))
}

/// `2026-12-22 22:05:35.344 python[1:2] rest` → `("22:05:35", "rest")`.
fn system_stamp(line: &str) -> Option<(&str, &str)> {
    let mut words = line.splitn(4, ' ');
    let (date, time, _process, rest) = (words.next()?, words.next()?, words.next()?, words.next()?);
    let is_date = date.len() == 10 && date.as_bytes()[4] == b'-';
    Some((time.get(..8).filter(|_| is_date)?, rest))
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
        time: String::new(),
        level: Level::Info,
        message: line.to_string(),
        detail: None,
    };
    if let Some((time, rest)) = access_stamp(line) {
        entry.time = time.to_string();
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
        entry.time = time.to_string();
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

/// Entries at `min` severity or above matching `needle` (case-insensitive,
/// searches the detail too).
pub fn entries(text: &str, needle: &str, min: Level) -> Vec<Entry> {
    let needle = needle.to_lowercase();
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(parse_line)
        .filter(|e| e.level >= min)
        .filter(|e| {
            needle.is_empty()
                || e.message.to_lowercase().contains(&needle)
                || e.detail
                    .as_ref()
                    .is_some_and(|d| d.to_lowercase().contains(&needle))
        })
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
        assert_eq!(
            (stamped.level, stamped.time.is_empty()),
            (Level::Warn, false)
        );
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
        assert_eq!(
            (all[1].time.as_str(), all[1].level),
            ("22:02:53", Level::Error)
        );
        assert!(all[1].detail.as_ref().unwrap().contains("b.h:472"));
        assert_eq!(all[2].message, "POST /v1/chat/completions → 500");
        assert_eq!(all[3].time, "22:05:35");
        assert_eq!(all[3].message, "[LiteRT] Deleted folder");
    }

    #[test]
    fn filters_by_level_and_text_including_detail() {
        assert_eq!(entries(SAMPLE, "", Level::Error).len(), 2);
        assert_eq!(entries("warn\nfine\nerror", "", Level::Warn).len(), 2);
        assert_eq!(entries(SAMPLE, "B.H:472", Level::Info).len(), 1);
        assert!(entries(SAMPLE, "nothing", Level::Info).is_empty());
    }
}
