//! A helper the chat model can hand a task to. It works in a window of its
//! own, so what it reads and runs never fills the chat's, and only a short
//! answer comes back. On an NPU the model is small and its first prefill is
//! slow: the prompt is lean and the same model is reused, already warm.

use lmkit_core::openai::{Extras, HistoryMsg, Role, chat_stream_with_history};

use crate::tools::{self, Context};

/// Where the helper asks, and how much it can hold.
#[derive(Clone, Debug)]
pub struct Config {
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
    let mut round = 0;
    loop {
        let used: usize = history.iter().map(|m| m.content.len()).sum();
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
            let result = if tools::runs_unasked(call, &inner.enabled, inner.plain_read(call)) {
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
                let length = std::io::BufRead::lines(&mut reader)
                    .map_while(Result::ok)
                    .take_while(|line| !line.is_empty())
                    .filter_map(|line| {
                        line.to_lowercase()
                            .strip_prefix("content-length:")?
                            .trim()
                            .parse::<usize>()
                            .ok()
                    })
                    .next()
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
    fn the_answer_is_cut_to_a_share_of_the_window() {
        assert_eq!(cut("abcdef", 3), "abc…");
        assert_eq!(cut("abc", 3), "abc");
    }
}
