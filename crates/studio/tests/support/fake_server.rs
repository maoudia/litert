//! Stand-in for the `litert-lm` binary (studio tests): compiled with plain
//! rustc, one variant per --cfg flag. Names contain "litert" so the
//! pid-reuse guard in stop accepts them.
//! - --cfg fake_sleep: stay alive 60s (a "server")
//! - --cfg fake_fail:  exit immediately with code 3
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
    std::process::exit(0);
}