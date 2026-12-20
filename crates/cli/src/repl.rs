//! Interactive chat loop: read lines, send each as a turn, keep history in
//! the server-side conversation semantics of the OpenAI API.

use std::io::{BufRead, Write};

use litert_core::openai;

/// Read lines from `input`, send each as a chat turn, until EOF, `/exit`, or
/// `/quit`. Per-turn server errors are printed and the session continues.
#[allow(clippy::too_many_arguments)]
pub fn run(
    host: &str,
    port: u16,
    model: &str,
    system: Option<&str>,
    max_tokens: Option<u32>,
    stream: bool,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<(), String> {
    loop {
        out.write_all(b"> ")
            .map_err(|e| format!("cannot write prompt: {e}"))?;
        out.flush()
            .map_err(|e| format!("cannot write prompt: {e}"))?;
        let mut line = String::new();
        let n = input
            .read_line(&mut line)
            .map_err(|e| format!("cannot read input: {e}"))?;
        if n == 0 {
            break;
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line == "/exit" || line == "/quit" {
            break;
        }
        let turn = openai::send_turn(host, port, model, line, system, max_tokens, stream, out);
        if let Err(e) = turn {
            // Keep the session alive on per-turn errors.
            writeln!(out, "error: {e}").map_err(|e| format!("cannot write output: {e}"))?;
        }
    }
    Ok(())
}
