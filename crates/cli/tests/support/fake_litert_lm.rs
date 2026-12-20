//! Stand-in for the `litert-lm` binary, used by integration tests.
//!
//! The tests compile this source with plain `rustc` (no crates.io deps) and
//! an extra `--cfg` flag per variant, producing native binaries:
//!
//! - `--cfg fake_sleep`       stay alive up to 60s (a "server")
//! - `--cfg fake_fail`        exit immediately with code 3
//! - `--cfg fake_ignore_term` ignore SIGTERM (unix), exit after 30s
//! - `--cfg fake_echo`        write argv to `<exe_dir>/<exe_stem>.args`, exit 0
//!
//! Variant names always contain "litert" so the pid-reuse guard in `stop`
//! accepts them. The mode lives in the binary, not the environment, so tests
//! never mutate process env.

use std::time::Duration;

fn main() {
    #[cfg(fake_sleep)]
    {
        for _ in 0..60 {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    #[cfg(fake_fail)]
    {
        std::process::exit(3);
    }
    #[cfg(fake_ignore_term)]
    {
        #[cfg(unix)]
        {
            // SIGTERM = 15, SIG_IGN = 1 on both Linux and macOS.
            unsafe extern "C" {
                fn signal(sig: i32, handler: usize) -> usize;
            }
            // SAFETY: install SIG_IGN for SIGTERM; single-threaded helper.
            unsafe { signal(15, 1) };
        }
        for _ in 0..30 {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    #[cfg(fake_echo)]
    {
        let exe = std::env::current_exe().expect("current exe");
        let stem = exe
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let args = std::env::args().skip(1).collect::<Vec<_>>().join("\n");
        let _ = std::fs::write(exe.with_file_name(format!("{stem}.args")), args);
        std::process::exit(0);
    }
    std::process::exit(0);
}
