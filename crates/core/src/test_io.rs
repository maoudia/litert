//! Failing IO doubles and mock servers shared by unit tests.
//!
//! This module exists only in test builds and is excluded from coverage:
//! it is test scaffolding, and its trait-required methods (`read`,
//! `consume`, `flush`) exist to satisfy traits, not to be product logic.

use std::io::{BufRead, Write};

/// Fails write/flush calls after the first `fail_after` succeed.
pub struct FailingWriter {
    pub fail_after: usize,
    pub calls: usize,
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

/// fill_buf fails after the first `fail_after` calls succeed (with EOF).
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

/// Yields `data` line by line, then fails on the next read.
pub struct DataThenFailReader {
    pub data: Vec<u8>,
    pos: usize,
}

impl DataThenFailReader {
    pub fn new(data: &[u8]) -> Self {
        Self {
            data: data.to_vec(),
            pos: 0,
        }
    }
}

impl std::io::Read for DataThenFailReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let b = self.fill_buf()?;
        let n = b.len().min(buf.len());
        buf[..n].copy_from_slice(&b[..n]);
        self.consume(n);
        Ok(n)
    }
}

impl BufRead for DataThenFailReader {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        if self.pos >= self.data.len() {
            return Err(std::io::Error::other("test: read failure after data"));
        }
        Ok(&self.data[self.pos..])
    }
    fn consume(&mut self, amt: usize) {
        self.pos += amt;
    }
}

/// One-shot JSON server on an ephemeral port: accepts a single connection,
/// drains the request (headers, then the Content-Length body — callers POST
/// JSON), and replies `HTTP/1.1 200 OK` with `body`. Enough HTTP for ureq's
/// `openai::models`/`chat`/`embed` and the domain logic built on them.
/// Returns (port, handle for the server thread).
pub fn spawn_json_server(body: String) -> (u16, std::thread::JoinHandle<()>) {
    use std::io::Read;
    use std::net::TcpListener;
    use std::time::Duration;

    const HEADER_SEP: &[u8] = b"\r\n\r\n";
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        // Watchdog: if no client connects within ~10s — e.g. a mutant that
        // skips the request entirely — fail the mock thread instead of
        // blocking join() forever, so the suite fails FAST instead of
        // hanging.
        listener.set_nonblocking(true).unwrap();
        let mut accepted = None;
        for _ in 0..500 {
            if let Ok((stream, _)) = listener.accept() {
                accepted = Some(stream);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut stream = accepted.expect("test JSON server: no client connected within 10s");
        // macOS lets an accepted socket inherit the listener's
        // non-blocking flag: put the stream back to blocking, or the drain
        // reads below fail with WouldBlock instead of waiting for data.
        stream.set_nonblocking(false).unwrap();
        // Drain the request so the client is never left writing into a
        // closed socket (which would reset the connection before it can
        // read the reply).
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            if let Some(pos) = buf.windows(HEADER_SEP.len()).position(|w| w == HEADER_SEP) {
                break pos + HEADER_SEP.len();
            }
            let n = stream.read(&mut chunk).unwrap();
            assert!(n > 0, "client closed before end of headers");
            buf.extend_from_slice(&chunk[..n]);
        };
        let head = String::from_utf8_lossy(&buf[..header_end]);
        let content_length: usize = head
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, value)| value.trim().parse().ok())
            .unwrap_or(0);
        let mut body_len = buf.len() - header_end;
        while body_len < content_length {
            let n = stream.read(&mut chunk).unwrap();
            assert!(n > 0, "client closed before end of body");
            body_len += n;
        }
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body.as_bytes());
        let _ = stream.flush();
    });
    (port, handle)
}
