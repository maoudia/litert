//! A helper the chat model can hand a task to. It works in a window of its
//! own, so what it reads and runs never fills the chat's, and only a short
//! answer comes back. On an NPU the model is small and its first prefill is
//! slow: the prompt is lean and the same model is reused, already warm.

use lmkit_core::openai::{Extras, HistoryMsg, Role, chat_stream_with_history};

use crate::tools::{self, Context};

/// What a helper has done so far, and the way to stop it; shared with the
/// card that shows it.
#[derive(Clone, Debug, Default)]
pub struct Watch {
    steps: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Watch {
    /// A new run starts from nothing.
    pub fn reset(&self) {
        self.steps.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.stop.store(false, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn log(&self, step: String) {
        self.steps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(step);
    }

    /// The latest `n` steps, oldest first.
    pub fn last(&self, n: usize) -> Vec<String> {
        let steps = self.steps.lock().unwrap_or_else(|e| e.into_inner());
        steps[steps.len().saturating_sub(n)..].to_vec()
    }

    pub fn stop(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Where the helper asks, and how much it can hold.
#[derive(Clone, Debug)]
pub struct Config {
    pub watch: Watch,
    pub host: String,
    pub port: u16,
    pub model: String,
    /// The model's context window, in tokens.
    pub window: u64,
}

pub const TOOL: &str = "run_agent";
const ROUNDS: usize = 6;
/// Characters to a token, low on purpose so the window is not overrun.
const CHARS_PER_TOKEN: usize = 3;
const SYSTEM: &str = "You help another assistant with one task. Use the tools when you need \
them, then reply with the facts found and nothing else.";

/// Run `task` to the end and give back its answer.
pub fn run(config: &Config, context: &Context, task: &str) -> Result<String, String> {
    // No helper starts another, and a call that needs asking is refused: the
    // card that can ask comes later.
    let mut enabled = context.enabled.clone();
    enabled.agents = false;
    let inner = Context {
        enabled,
        agent: None,
        ..context.clone()
    };
    let window = config.window as usize * CHARS_PER_TOKEN;
    let mut history = vec![message(Role::User, task)];
    let mut early = false;
    for round in 0.. {
        if config.watch.stopped() {
            return Err("stopped by the user".into());
        }
        let used: usize = history.iter().map(|m| m.content.len()).sum();
        config.watch.log(format!(
            "round {} · {} / {} tokens",
            round + 1,
            used / CHARS_PER_TOKEN,
            config.window
        ));
        early = early || used * 5 > window * 4;
        // The last round, or a full window, has no tools: it must answer.
        let last = early || round >= ROUNDS;
        let extras = Extras {
            thinking: Some(false),
            tools: if last {
                Vec::new()
            } else {
                tools::builtin(&inner.enabled)
            },
            ..Extras::default()
        };
        let mut text = Vec::new();
        let reply = chat_stream_with_history(
            &config.host,
            config.port,
            &config.model,
            &history,
            "",
            Some(SYSTEM),
            None,
            &extras,
            &mut text,
        )?;
        let text = String::from_utf8_lossy(&text).trim().to_string();
        if reply.calls.is_empty() || last {
            let note = if early {
                "[stopped early: its window was full]\n"
            } else {
                ""
            };
            return Ok(format!("{note}{}", cut(&text, window / 4)));
        }
        history.push(HistoryMsg {
            tool_calls: reply.calls.clone(),
            ..message(Role::Assistant, &text)
        });
        for call in &reply.calls {
            let unasked = tools::runs_unasked(call, &inner.enabled, inner.plain_read(call));
            let verb = if unasked { "ran" } else { "refused" };
            config.watch.log(format!("{verb} {}", call.name));
            let result = if unasked {
                inner.run(call).unwrap_or_else(|e| format!("Error: {e}"))
            } else {
                "Error: this needs the user's approval, which a helper cannot ask for. \
                 Do without it."
                    .into()
            };
            history.push(HistoryMsg {
                tool_call_id: Some(call.id.clone()),
                ..message(Role::Tool, &result)
            });
        }
    }
    unreachable!("the last round always returns")
}

fn message(role: Role, content: &str) -> HistoryMsg {
    HistoryMsg {
        role,
        content: content.into(),
        parts: Vec::new(),
        tool_calls: Vec::new(),
        tool_call_id: None,
    }
}

/// The start of `text`, as much as `chars` characters hold.
fn cut(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::Enabled;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    /// A server that answers each request with the next of `replies`
    /// (server-sent events) and keeps what it was asked.
    fn serve(replies: Vec<&'static str>) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let kept = seen.clone();
        std::thread::spawn(move || {
            let mut replies = replies.into_iter();
            for mut stream in listener.incoming().flatten() {
                let mut request = Vec::new();
                let mut chunk = [0; 8192];
                loop {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    request.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&request);
                    let done = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                        let length = head
                            .to_lowercase()
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:")?.trim().parse().ok())
                            .unwrap_or(0usize);
                        body.len() >= length
                    });
                    if n == 0 || done {
                        break;
                    }
                }
                kept.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&request).into_owned());
                let body = replies.next().unwrap_or("data: [DONE]\n\n");
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (port, seen)
    }

    fn config(port: u16, window: u64) -> Config {
        Config {
            watch: Watch::default(),
            host: "127.0.0.1".into(),
            port,
            model: "m".into(),
            window,
        }
    }

    fn context(dir: &std::path::Path, approval: tools::Approval) -> Context {
        Context {
            home: dir.into(),
            folder: dir.into(),
            enabled: Enabled {
                shell: true,
                agents: true,
                approval,
                ..Default::default()
            },
            agent: None,
        }
    }

    const ASKS_FOR_A_FILE: &str = concat!(
        r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"read_file","arguments":"{\"path\":\"a.txt\"}"}}]}}]}"#,
        "\n\ndata: [DONE]\n\n"
    );
    const ANSWERS: &str = concat!(
        r#"data: {"choices":[{"delta":{"content":"it says hello"}}]}"#,
        "\n\ndata: [DONE]\n\n"
    );

    #[test]
    fn a_helper_reads_a_file_and_answers_with_what_it_found() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
        let (port, seen) = serve(vec![ASKS_FOR_A_FILE, ANSWERS]);
        let context = context(dir.path(), tools::Approval::Reads);
        let answer = run(&config(port, 8192), &context, "what is in a.txt").unwrap();
        assert_eq!(answer, "it says hello");
        let second = seen.lock().unwrap()[1].clone();
        assert!(
            second.contains("hello") && second.contains("c1"),
            "{second}"
        );
        // A helper cannot start another.
        assert!(!second.contains(TOOL), "{second}");
    }

    #[test]
    fn a_call_that_needs_asking_is_refused_not_run() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
        let (port, seen) = serve(vec![ASKS_FOR_A_FILE, ANSWERS]);
        let context = context(dir.path(), tools::Approval::Ask);
        run(&config(port, 8192), &context, "read it").unwrap();
        let second = seen.lock().unwrap()[1].clone();
        assert!(
            second.contains("approval") && !second.contains("hello"),
            "{second}"
        );
    }

    #[test]
    fn a_full_window_ends_the_work_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        // A window of 4 tokens is full at once: the first round must answer.
        let (port, seen) = serve(vec![ANSWERS]);
        let context = context(dir.path(), tools::Approval::Reads);
        let answer = run(&config(port, 4), &context, "a long enough task to fill it").unwrap();
        assert!(answer.starts_with("[stopped early"), "{answer}");
        assert!(!seen.lock().unwrap()[0].contains(r#""tools""#));
    }

    #[test]
    fn the_watch_shows_the_steps_and_a_stop_ends_the_run() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
        let (port, _) = serve(vec![ASKS_FOR_A_FILE, ANSWERS]);
        let context = context(dir.path(), tools::Approval::Reads);
        let config = config(port, 8192);
        run(&config, &context, "read it").unwrap();
        let steps = config.watch.last(10);
        assert_eq!(steps[0], "round 1 · 2 / 8192 tokens");
        assert_eq!(steps[1], "ran read_file");
        assert!(steps[2].starts_with("round 2"), "{steps:?}");
        config.watch.stop();
        assert_eq!(
            run(&config, &context, "x").unwrap_err(),
            "stopped by the user"
        );
        config.watch.reset();
        assert!(config.watch.last(10).is_empty());
    }

    #[test]
    fn the_answer_is_cut_to_a_share_of_the_window() {
        assert_eq!(cut("abcdef", 3), "abc…");
        assert_eq!(cut("abc", 3), "abc");
    }
}
