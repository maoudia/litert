//! A helper the chat model can hand a task to. It works in a window of its
//! own, so what it reads and runs never fills the chat's, and only a short
//! answer comes back. On an NPU the model is small and its first prefill is
//! slow: the prompt is lean and the same model is reused, already warm.

use lmkit_core::openai::{Extras, HistoryMsg, Role, ToolCall, chat_stream_with_history};

use crate::tools::{self, Context};

/// A call waiting for the user's yes or no, and where to send it.
type Question = (ToolCall, std::sync::mpsc::Sender<bool>);

/// What a helper has done so far, and the way to stop it; shared with the
/// card that shows it.
#[derive(Clone, Debug, Default)]
pub struct Watch {
    steps: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// A call waiting for the user's yes or no, and where to send it.
    asking: std::sync::Arc<std::sync::Mutex<Option<Question>>>,
}

impl Watch {
    /// A new run starts from nothing.
    pub fn reset(&self) {
        self.steps.lock().unwrap().clear();
        self.stop.store(false, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn log(&self, step: String) {
        self.steps.lock().unwrap().push(step);
    }

    /// The latest `n` steps, oldest first.
    pub fn last(&self, n: usize) -> Vec<String> {
        let steps = self.steps.lock().unwrap();
        steps[steps.len().saturating_sub(n)..].to_vec()
    }

    /// Wait for the user to allow `call`; a stop counts as no.
    fn ask(&self, call: &ToolCall) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        *self.asking.lock().unwrap() = Some((call.clone(), tx));
        let said = loop {
            match rx.recv_timeout(std::time::Duration::from_millis(200)) {
                Ok(yes) => break yes,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if !self.stopped() => {}
                Err(_) => break false,
            }
        };
        self.asking.lock().unwrap().take();
        said
    }

    #[cfg(test)]
    pub fn ask_for_test(&self, name: &str) -> bool {
        self.ask(&ToolCall {
            id: "q".into(),
            name: name.into(),
            arguments: "{}".into(),
        })
    }

    /// The call waiting for an answer.
    pub fn pending(&self) -> Option<ToolCall> {
        let asking = self.asking.lock().unwrap();
        asking.as_ref().map(|(call, _)| call.clone())
    }

    /// The user's answer to [`Watch::pending`].
    pub fn answer(&self, yes: bool) {
        let asking = self.asking.lock().unwrap().take();
        if let Some((_, tx)) = asking {
            let _ = tx.send(yes);
        }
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
    // No helper starts another, and a call that needs asking waits for the
    // user's answer on the card.
    let mut enabled = context.enabled.clone();
    enabled.agents = false;
    let inner = Context {
        enabled,
        ..context.clone()
    };
    let window = config.window as usize * CHARS_PER_TOKEN;
    let mut history = vec![message(Role::User, task)];
    let mut early = false;
    let mut round = 0;
    loop {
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
            if !unasked {
                config.watch.log(format!("asks to run {}", call.name));
            }
            // Same rules as the chat: what it would ask about, the helper asks.
            let allowed = unasked || config.watch.ask(call);
            let verb = if allowed { "ran" } else { "was refused" };
            config.watch.log(format!("{} {verb}", call.name));
            let result = if allowed {
                inner.run(call).unwrap_or_else(|e| format!("Error: {e}"))
            } else {
                "Error: the user did not allow this. Do without it.".into()
            };
            history.push(HistoryMsg {
                tool_call_id: Some(call.id.clone()),
                ..message(Role::Tool, &result)
            });
        }
        round += 1;
    }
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
                // Headers line by line, then exactly the body they announce:
                // no dependence on how the bytes were split in transit.
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let headers: Vec<String> = std::io::BufRead::lines(&mut reader)
                    .map_while(Result::ok)
                    .take_while(|line| !line.is_empty())
                    .collect();
                let length = headers
                    .iter()
                    .find_map(|line| {
                        line.to_lowercase()
                            .strip_prefix("content-length:")?
                            .trim()
                            .parse::<usize>()
                            .ok()
                    })
                    .unwrap_or(0);
                let mut body = vec![0; length];
                let _ = reader.read_exact(&mut body);
                kept.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&body).into_owned());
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
        let first = seen.lock().unwrap()[0].replace([' ', '\n'], "");
        assert!(first.contains(r#""reasoning_effort":"none""#), "{first}");
        assert!(first.contains(r#""tools""#), "{first}");
        let second = seen.lock().unwrap()[1].replace([' ', '\n'], "");
        assert!(second.contains("hello"), "{second}");
        assert!(second.contains(r#""tool_calls""#), "{second}");
        assert!(second.contains(r#""tool_call_id":"c1""#), "{second}");
        // A helper cannot start another.
        assert!(!second.contains(TOOL), "{second}");
    }

    /// Answer the helper's question as soon as it asks.
    fn answering(watch: &Watch, yes: bool) -> std::thread::JoinHandle<()> {
        let watch = watch.clone();
        std::thread::spawn(move || {
            let since = std::time::Instant::now();
            while watch.pending().is_none() && since.elapsed().as_secs() < 10 {}
            watch.answer(yes);
        })
    }

    #[test]
    fn a_call_that_needs_asking_waits_for_the_user() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
        for (yes, ran) in [(true, true), (false, false)] {
            let (port, seen) = serve(vec![ASKS_FOR_A_FILE, ANSWERS]);
            let context = context(dir.path(), tools::Approval::Ask);
            let config = config(port, 8192);
            let user = answering(&config.watch, yes);
            run(&config, &context, "read it").unwrap();
            user.join().unwrap();
            let second = seen.lock().unwrap()[1].clone();
            assert_eq!(second.contains("hello"), ran, "{second}");
            assert_eq!(second.contains("did not allow"), !ran, "{second}");
        }
    }

    #[test]
    fn a_helper_that_asks_for_a_helper_is_turned_down() {
        const ASKS_FOR_A_HELPER: &str = concat!(
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c2","function":{"name":"run_agent","arguments":"{\"task\":\"again\"}"}}]}}]}"#,
            "\n\ndata: [DONE]\n\n"
        );
        let dir = tempfile::tempdir().unwrap();
        let (port, seen) = serve(vec![ASKS_FOR_A_HELPER, ANSWERS]);
        let mut context = context(dir.path(), tools::Approval::Full);
        context.agent = Some(config(port, 8192));
        let config = config(port, 8192);
        // Off inside a helper, so it asks; even a yes finds no one to hand to.
        let user = answering(&config.watch, true);
        let answer = run(&config, &context, "x").unwrap();
        user.join().unwrap();
        assert_eq!(answer, "it says hello");
        // The second request is the helper's own, not one of a helper's helper.
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[1].contains("Error:"), "{}", seen[1]);
    }

    #[test]
    fn a_question_waits_for_a_slow_answer() {
        let watch = Watch::default();
        let waiting = watch.clone();
        let asked = std::thread::spawn(move || waiting.ask_for_test("read_file"));
        std::thread::sleep(std::time::Duration::from_millis(500));
        watch.answer(true);
        assert!(asked.join().unwrap());
    }

    #[test]
    fn a_window_is_full_past_four_fifths_and_the_answer_takes_a_quarter_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let context = context(dir.path(), tools::Approval::Reads);
        // 5 tokens are 15 characters: 12 still fit, 13 do not.
        for (task, early) in [("twelve chars", false), ("thirteen char", true)] {
            let (port, seen) = serve(vec![ANSWERS]);
            let answer = run(&config(port, 5), &context, task).unwrap();
            assert_eq!(answer.starts_with("[stopped early"), early, "{answer}");
            assert!(answer.ends_with("it …"), "{answer}");
            assert_eq!(seen.lock().unwrap()[0].contains(r#""tools""#), !early);
        }
    }

    #[test]
    fn a_stop_answers_no_to_a_waiting_question() {
        let watch = Watch::default();
        let waiting = watch.clone();
        let call = ToolCall {
            id: "c".into(),
            name: "read_file".into(),
            arguments: "{}".into(),
        };
        let asked = std::thread::spawn(move || waiting.ask(&call));
        while watch.pending().is_none() {}
        watch.stop();
        assert!(!asked.join().unwrap());
        // Nobody asked: an answer goes nowhere.
        watch.answer(true);
    }

    #[test]
    fn a_failing_tool_is_told_to_the_helper_and_a_dead_server_ends_the_run() {
        let dir = tempfile::tempdir().unwrap();
        // The file asked for is not there.
        let (port, seen) = serve(vec![ASKS_FOR_A_FILE, ANSWERS]);
        let context = context(dir.path(), tools::Approval::Auto);
        run(&config(port, 8192), &context, "read it").unwrap();
        assert!(seen.lock().unwrap()[1].contains("Error:"));
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        assert!(run(&config(port, 8192), &context, "x").is_err());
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
        assert_eq!(steps[1], "read_file ran");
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
