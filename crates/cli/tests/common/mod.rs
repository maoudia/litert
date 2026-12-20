//! Shared integration-test helpers: a mock OpenAI-compatible HTTP server,
//! fake `litert-lm` binaries, and Ctx builders.
//!
//! Coverage only counts `src/`, so nothing here is coverage-constrained;
//! the goal is determinism and no process-env mutation.
//!
//! Each test binary uses only part of this module, hence the allow.
#![allow(dead_code)]

use std::ffi::OsString;
use std::io::{BufRead, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use lmkit_cli::cli::Ctx;

// ------------------------------------------------------------------ mock HTTP

#[derive(Debug)]
pub struct MockRequest {
    pub method: String,
    pub path: String,
    pub body: String,
}

pub struct MockResponse {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

impl MockResponse {
    pub fn json(status: u16, body: serde_json::Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: serde_json::to_vec(&body).unwrap(),
        }
    }

    pub fn sse(body: &str) -> Self {
        Self {
            status: 200,
            content_type: "text/event-stream",
            body: body.as_bytes().to_vec(),
        }
    }
}

/// A one-request-at-a-time HTTP server on an ephemeral port.
pub struct MockServer {
    port: u16,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MockServer {
    pub fn start(
        handler: impl Fn(&MockRequest) -> MockResponse + Send + Sync + 'static,
    ) -> MockServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        let port = listener.local_addr().expect("mock addr").port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            // flatten: accept errors just skip the connection.
            for stream in listener.incoming().flatten() {
                if stop_flag.load(Ordering::SeqCst) {
                    break;
                }
                let mut stream = stream;
                if let Ok(req) = read_request(&mut stream) {
                    let resp = handler(&req);
                    let _ = write_response(&mut stream, &resp);
                }
            }
        });
        MockServer {
            port,
            stop,
            handle: Some(handle),
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Unblock the thread's accept() so it observes the stop flag.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn find_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

fn read_request(stream: &mut TcpStream) -> std::io::Result<MockRequest> {
    use std::io::Read;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos + 4;
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Err(std::io::Error::other("closed before headers"));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or_default().to_string();
    let mut parts = request_line.split(' ');
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let content_length = head.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        if k.eq_ignore_ascii_case("content-length") {
            v.trim().parse::<usize>().ok()
        } else {
            None
        }
    });
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_length.unwrap_or(0) {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Ok(MockRequest {
        method,
        path,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn write_response(stream: &mut TcpStream, resp: &MockResponse) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {} OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        resp.status,
        resp.content_type,
        resp.body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&resp.body)?;
    stream.flush()
}

// ------------------------------------------------------------- fake litert-lm

/// Fake binary file name. On Windows, CreateProcess resolves extension-less
/// names by appending `.exe`, so name the artifact with its real extension.
fn fake_name(base: &str) -> String {
    #[cfg(windows)]
    {
        format!("{base}.exe")
    }
    #[cfg(not(windows))]
    {
        base.to_string()
    }
}

fn compile_fake(cfg_flag: &str, base_name: &str) -> PathBuf {
    // Unique per test process: test files run as parallel processes.
    let out = std::env::temp_dir().join(fake_name(&format!("{base_name}_{}", std::process::id())));
    let source =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/fake_litert_lm.rs");
    let status = std::process::Command::new("rustc")
        .args(["--edition", "2024", "--cfg", cfg_flag, "-o"])
        .arg(&out)
        .arg(&source)
        .status()
        .expect("run rustc to build a fake litert-lm");
    assert!(status.success(), "rustc failed to build {base_name}");
    out
}

// Each variant gets its own lazy static so variants compile independently.
macro_rules! fake_variant {
    ($name:ident, $cfg:expr, $base:expr) => {
        pub fn $name() -> &'static Path {
            static SLOT: OnceLock<PathBuf> = OnceLock::new();
            SLOT.get_or_init(|| compile_fake($cfg, $base)).as_path()
        }
    };
}

fake_variant!(fake_sleep, "fake_sleep", "fake_litert_lm_sleep");
fake_variant!(fake_fail, "fake_fail", "fake_litert_lm_fail");
fake_variant!(
    fake_ignore_term,
    "fake_ignore_term",
    "fake_litert_lm_ignore_term"
);
fake_variant!(fake_echo_base, "fake_echo", "fake_litert_lm_echo");

/// Per-test path to the echo fake, so concurrent tests never share its args
/// file (`<exe_stem>.args` next to the binary).
///
/// Hard-linked, not copied: on Linux, exec'ing a file another thread just
/// wrote intermittently fails with ETXTBSY ("Text file busy") — reproduced
/// at ~40% under 8-thread copy+exec load, 0% with a hard link (no fresh
/// write) or with a pause after the copy. The link and the base live under
/// the same temp dir, so they are on one filesystem; the copy+pause fallback
/// covers exotic setups where the link fails anyway.
pub fn fake_echo(test_name: &str, dir: &Path) -> PathBuf {
    let dest = dir.join(fake_name(&format!("litert_fake_echo_{test_name}")));
    if std::fs::hard_link(fake_echo_base(), &dest).is_err() {
        std::fs::copy(fake_echo_base(), &dest).expect("copy fake echo binary");
        std::thread::sleep(Duration::from_millis(2));
    }
    dest
}

/// Args the echo fake recorded, or empty if it never ran.
pub fn echo_args(exe: &Path) -> String {
    let stem = exe
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    std::fs::read_to_string(exe.with_file_name(format!("{stem}.args"))).unwrap_or_default()
}

// ------------------------------------------------------------------- Ctx bits

/// Cloneable in-memory write sink for assertions.
#[derive(Clone, Default)]
pub struct SharedBuf(pub Arc<Mutex<Vec<u8>>>);

impl Write for SharedBuf {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Ctx wired to `state_dir` with in-memory IO and short timeouts.
pub fn ctx(state_dir: &Path) -> (Ctx, SharedBuf, SharedBuf) {
    let out = SharedBuf::default();
    let err = SharedBuf::default();
    let ctx = Ctx {
        state_dir: state_dir.to_path_buf(),
        bin: None,
        model: None,
        stdin: Box::new(std::io::Cursor::new("")),
        stdin_is_tty: false,
        out: Box::new(out.clone()),
        err: Box::new(err.clone()),
        interrupt: Arc::new(AtomicBool::new(false)),
        ready_timeout: Duration::from_millis(300),
        stop_grace: Duration::from_millis(300),
    };
    (ctx, out, err)
}

pub fn run(ctx: &mut Ctx, args: &[&str]) -> std::process::ExitCode {
    lmkit_cli::run_with(ctx, args.iter().map(|a| OsString::from(*a)))
}

pub fn out_str(buf: &SharedBuf) -> String {
    String::from_utf8(buf.0.lock().unwrap().clone()).unwrap()
}

/// Fails write/flush calls after the first `fail_after` succeed.
pub struct FailingWriter {
    pub fail_after: usize,
    pub calls: usize,
}

/// Fails when a write contains `marker`. Robust against `write_fmt` splitting
/// one `writeln!` into several write calls (literal pieces + arguments).
pub struct MarkerFailingWriter {
    pub marker: &'static str,
}

impl Write for MarkerFailingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if String::from_utf8_lossy(buf).contains(self.marker) {
            return Err(std::io::Error::other("test: write failure"));
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Write for FailingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.calls += 1;
        if self.calls > self.fail_after {
            return Err(std::io::Error::other("test: write failure"));
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.calls += 1;
        if self.calls > self.fail_after {
            return Err(std::io::Error::other("test: flush failure"));
        }
        Ok(())
    }
}

/// read fails after the first `fail_after` fill_buf calls succeed (with EOF).
pub struct FailingReader {
    pub fail_after: usize,
    pub calls: usize,
}

impl std::io::Read for FailingReader {
    fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
        self.fill_buf().map(|b| b.len())
    }
}

impl BufRead for FailingReader {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        self.calls += 1;
        if self.calls > self.fail_after {
            return Err(std::io::Error::other("test: read failure"));
        }
        Ok(&[])
    }
    fn consume(&mut self, _amt: usize) {}
}
