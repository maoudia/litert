//! Serving statistics. Token numbers come from the chats this app ran (the
//! server reports usage per response and keeps none itself); request
//! activity comes from the server log, so it covers every client.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// Unix seconds.
    pub at: u64,
    pub model: String,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cached_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
    pub first_token_ms: u64,
    pub total_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub requests: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cached_tokens: u64,
    /// Average wait for the first reply token, model loading included.
    pub first_token_ms: Option<u64>,
    pub generation_tps: Option<f64>,
}

impl Record {
    /// Uncached prompt tokens per second up to the first reply token. Unknown
    /// while thinking, which also happens before that token.
    pub fn prefill_tps(&self) -> Option<f64> {
        let tokens = self.prompt_tokens.saturating_sub(self.cached_tokens);
        (self.reasoning_tokens == 0 && self.first_token_ms > 0 && tokens > 0)
            .then_some(tokens as f64 * 1000. / self.first_token_ms as f64)
    }

    pub fn decode_tps(&self) -> Option<f64> {
        // While thinking, tokens were produced over the whole turn.
        let (tokens, ms) = if self.reasoning_tokens > 0 {
            (self.completion_tokens, self.total_ms)
        } else {
            (
                self.completion_tokens.saturating_sub(1),
                self.total_ms.saturating_sub(self.first_token_ms),
            )
        };
        (ms > 0 && tokens > 0).then_some(tokens as f64 * 1000. / ms as f64)
    }

    /// `NPU · prefill 41 tok/s · decode 62 tok/s · first token 0.7 s`.
    ///
    /// shortcut: the first token after a load includes the load time, which
    /// the server does not report, so that reply reads a low prefill.
    /// When the reply was made, as a wall-clock time in `zone`.
    pub fn clock(&self, zone: jiff::tz::TimeZone) -> Option<String> {
        let at = jiff::Timestamp::from_second(i64::try_from(self.at).ok()?).ok()?;
        (self.at > 0).then(|| at.to_zoned(zone).strftime("%H:%M").to_string())
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(backend) = crate::engine::split_spec(&self.model).1 {
            parts.push(backend.id().to_uppercase());
        }
        if let Some(v) = self.prefill_tps() {
            parts.push(format!("prefill {v:.0} tok/s"));
        }
        if let Some(v) = self.decode_tps() {
            parts.push(format!("decode {v:.0} tok/s"));
        }
        parts.push(format!(
            "first token {:.1} s",
            self.first_token_ms as f64 / 1000.
        ));
        parts.push(format!("{} tokens", self.completion_tokens));
        if self.reasoning_tokens > 0 {
            parts.push(format!("{} thinking", self.reasoning_tokens));
        }
        parts.join(" · ")
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn file(state_dir: &Path) -> PathBuf {
    state_dir.join("stats.jsonl")
}

/// Best effort: losing a statistic must never fail a chat.
pub fn append(file: &Path, record: &Record) {
    // A `Value` prints without failing, unlike serializing to a `String`.
    let line = serde_json::json!(record);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
    {
        let _ = writeln!(f, "{line}");
    }
}

pub fn load(file: &Path) -> Vec<Record> {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

pub fn summarize<'a>(records: impl IntoIterator<Item = &'a Record>) -> Summary {
    let mut s = Summary::default();
    let (mut waited_ms, mut generation_ms, mut generated) = (0, 0, 0);
    for r in records {
        s.requests += 1;
        s.prompt_tokens += r.prompt_tokens;
        s.completion_tokens += r.completion_tokens;
        s.cached_tokens += r.cached_tokens;
        waited_ms += r.first_token_ms;
        generation_ms += r.total_ms.saturating_sub(r.first_token_ms);
        // The first token is what ends the wait; the rest are generated after it.
        generated += r.completion_tokens.saturating_sub(1);
    }
    s.first_token_ms = waited_ms.checked_div(s.requests);
    s.generation_tps = (generation_ms > 0 && generated > 0)
        .then_some(generated as f64 * 1000. / generation_ms as f64);
    s
}

/// `950`, `12.3K`, `4.1M`.
pub fn compact(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}K", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Day {
    /// `22/Dec`, in the server's local time.
    pub label: String,
    pub hours: [u32; 24],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Activity {
    pub ok: u64,
    pub failed: u64,
    /// Oldest first, only days that saw requests.
    pub days: Vec<Day>,
}

/// Generation requests (`POST`) in the server log, by day and hour.
pub fn activity(log: &str, keep_days: usize) -> Activity {
    let mut out = Activity::default();
    // Log order is chronological, so (position of first sight) orders days.
    let mut order: Vec<String> = Vec::new();
    let mut days: BTreeMap<String, [u32; 24]> = BTreeMap::new();
    for line in log.lines() {
        // 127.0.0.1 - - [22/Dec/2026 22:02:53] "POST /v1/... HTTP/1.1" 500 -
        let Some((_, rest)) = line.split_once('[') else {
            continue;
        };
        let Some((stamp, request)) = rest.split_once("] \"POST /v1/") else {
            continue;
        };
        let Some((date, time)) = stamp.split_once(' ') else {
            continue;
        };
        let Some(hour) = time.get(..2).and_then(|h| h.parse::<usize>().ok()) else {
            continue;
        };
        let status = request.split_whitespace().rev().nth(1).unwrap_or_default();
        if status.starts_with('2') {
            out.ok += 1;
        } else {
            out.failed += 1;
        }
        let label = date.rsplit_once('/').map_or(date, |(d, _)| d).to_string();
        if !days.contains_key(&label) {
            order.push(label.clone());
        }
        if let Some(slot) = days.entry(label).or_insert([0; 24]).get_mut(hour) {
            *slot += 1;
        }
    }
    let skip = order.len().saturating_sub(keep_days);
    out.days = order
        .into_iter()
        .skip(skip)
        .map(|label| Day {
            hours: days[&label],
            label,
        })
        .collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_shows_its_time_when_it_has_one() {
        let at = |at| Record {
            at,
            ..Record::default()
        };
        assert_eq!(at(3660).clock(jiff::tz::TimeZone::UTC).unwrap(), "01:01");
        assert_eq!(at(0).clock(jiff::tz::TimeZone::UTC), None);
        assert_eq!(at(u64::MAX).clock(jiff::tz::TimeZone::UTC), None);
    }

    #[test]
    fn speeds_need_both_tokens_and_time() {
        let record = |prompt, completion, reasoning, first, total| Record {
            prompt_tokens: prompt,
            completion_tokens: completion,
            reasoning_tokens: reasoning,
            first_token_ms: first,
            total_ms: total,
            cached_tokens: prompt / 2,
            ..Record::default()
        };
        assert_eq!(record(10, 1, 0, 0, 0).prefill_tps(), None);
        assert_eq!(record(0, 11, 5, 500, 1000).decode_tps(), Some(11.));
        assert_eq!(record(0, 11, 0, 500, 1000).decode_tps(), Some(20.));
        assert_eq!(record(0, 11, 0, 500, 500).decode_tps(), None);
        assert_eq!(record(0, 1, 0, 500, 1000).decode_tps(), None);

        let two = [record(3, 4, 0, 100, 1100), record(5, 7, 0, 100, 1100)];
        let sum = summarize(&two);
        assert_eq!((sum.prompt_tokens, sum.completion_tokens), (8, 11));
        assert_eq!(sum.cached_tokens, 3);
        assert_eq!(
            summarize(&[record(0, 1, 0, 100, 1100)]).generation_tps,
            None
        );
        assert_eq!(summarize(&[record(0, 9, 0, 100, 100)]).generation_tps, None);
    }

    #[test]
    fn lines_that_are_not_requests_are_not_counted() {
        let log = "no bracket\n[no request\n[nospace] \"POST /v1/x HTTP/1.1\" 200 -\n\
                   [22/Dec/2026 xx:00:00] \"POST /v1/x HTTP/1.1\" 200 -\n\
                   [22/Dec/2026 25:00:00] \"POST /v1/x HTTP/1.1\" 200 -\n";
        let activity = activity(log, 7);
        assert_eq!((activity.ok, activity.failed), (1, 0));
        assert_eq!(activity.days[0].hours, [0; 24]);
    }

    #[test]
    fn a_summary_omits_what_was_not_measured() {
        let record = Record {
            completion_tokens: 1,
            first_token_ms: 1_000,
            total_ms: 1_000,
            ..Default::default()
        };
        assert_eq!(record.summary(), "first token 1.0 s · 1 tokens");
        assert!(now() > 1_700_000_000);
    }

    #[test]
    fn generation_speed_excludes_the_wait_for_the_first_token() {
        let dir = tempfile::tempdir().unwrap();
        let path = file(dir.path());
        let record = Record {
            prompt_tokens: 120,
            cached_tokens: 20,
            completion_tokens: 31,
            first_token_ms: 500,
            total_ms: 2_000,
            ..Default::default()
        };
        append(&path, &record);
        append(&path, &record);
        let s = summarize(&load(&path));
        assert_eq!((s.requests, s.prompt_tokens), (2, 240));
        assert_eq!(s.first_token_ms, Some(500));
        assert_eq!(s.generation_tps, Some(20.));
        assert_eq!(summarize(&[]).generation_tps, None);
    }

    #[test]
    fn activity_counts_posts_by_hour_in_log_order() {
        let log = "1.1.1.1 - - [30/Nov/2026 23:00:00] \"POST /v1/responses HTTP/1.1\" 200 -\n\
                   1.1.1.1 - - [01/Dec/2026 09:10:00] \"POST /v1/chat/completions HTTP/1.1\" 500 -\n\
                   1.1.1.1 - - [01/Dec/2026 09:20:00] \"GET /v1/models HTTP/1.1\" 200 -\n\
                   1.1.1.1 - - [01/Dec/2026 09:30:00] \"POST /v1/responses HTTP/1.1\" 200 -\n\
                   noise";
        let a = activity(log, 7);
        assert_eq!((a.ok, a.failed), (2, 1));
        assert_eq!(a.days[0].label, "30/Nov");
        assert_eq!((a.days.len(), a.days[1].hours[9]), (2, 2));
        assert_eq!(activity(log, 1).days.len(), 1);
    }

    #[test]
    fn reply_speeds() {
        let mut r = Record {
            prompt_tokens: 100,
            completion_tokens: 41,
            first_token_ms: 500,
            total_ms: 1_500,
            ..Default::default()
        };
        assert_eq!((r.prefill_tps(), r.decode_tps()), (Some(200.), Some(40.)));
        r.reasoning_tokens = 30;
        assert_eq!(r.prefill_tps(), None);
        assert!(r.summary().contains("30 thinking"));
        assert!(r.summary().starts_with("decode"));
        r.model = "m,npu".into();
        assert!(r.summary().starts_with("NPU · "));
    }

    #[test]
    fn a_statistic_that_cannot_be_written_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        append(dir.path(), &Record::default());
        assert!(load(dir.path()).is_empty());
    }

    #[test]
    fn compact_numbers() {
        assert_eq!(compact(950), "950");
        assert_eq!(compact(12_300), "12.3K");
        assert_eq!(compact(4_100_000), "4.1M");
    }
}
