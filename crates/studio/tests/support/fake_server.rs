//! Stand-in for the `litert-lm` binary (studio tests): compiled with plain
//! rustc, one variant per --cfg flag. Names contain "litert" so the
//! pid-reuse guard in stop accepts them.
//! - --cfg fake_sleep: stay alive 60s (a "server")
//! - --cfg fake_fail:  exit immediately with code 3
//! - --cfg fake_echo_stdout: write argv joined by "\n" plus a trailing
//!   newline to STDOUT, exit 0 — command tests assert the exact args the
//!   studio built for the real binary.
// The variants are mutually exclusive and some exit early (fake_fail), so
// the trailing `exit(0)` is unreachable for those — expected, not a bug.
#![allow(unreachable_code)]
fn main() {
    #[cfg(fake_sleep)]
    {
        for _ in 0..60 {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
    #[cfg(fake_fail)]
    {
        std::process::exit(3);
    }
    #[cfg(fake_echo_stdout)]
    {
        let argv: Vec<String> = std::env::args().skip(1).collect();
        let out = format!("{}\n", argv.join("\n"));
        use std::io::Write;
        let _ = std::io::stdout().write_all(out.as_bytes());
        let _ = std::io::stdout().flush();
    }
    std::process::exit(0);
}