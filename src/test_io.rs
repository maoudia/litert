//! Failing IO doubles shared by unit tests.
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
