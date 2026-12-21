//! Read and follow the server log file (`~/.lmkit/server.log`).

use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Print the whole log file.
pub fn print(path: &Path, out: &mut dyn Write) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| read_err(path, e))?;
    out.write_all(text.as_bytes())
        .map_err(|e| format!("cannot write output: {e}"))?;
    Ok(())
}

/// Follow the log file, writing new lines to `out`, until `stop` is set.
/// Starts at the end of the file: only new lines matter.
pub fn follow(path: &Path, out: &mut dyn Write, stop: &AtomicBool) -> Result<(), String> {
    let mut file = open(path)?;
    let _ = file.seek(SeekFrom::End(0));
    let mut reader = BufReader::new(file);
    follow_reader(&mut reader, out, stop)
}

fn follow_reader(
    reader: &mut dyn BufRead,
    out: &mut dyn Write,
    stop: &AtomicBool,
) -> Result<(), String> {
    let mut line = String::new();
    loop {
        if stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("cannot read log: {e}"))?;
        if n == 0 {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        out.write_all(line.as_bytes())
            .map_err(|e| format!("cannot write output: {e}"))?;
        out.flush()
            .map_err(|e| format!("cannot write output: {e}"))?;
    }
}

fn open(path: &Path) -> Result<File, String> {
    File::open(path).map_err(|e| read_err(path, e))
}

fn read_err(path: &Path, e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        format!("no log file at {} (server not started?)", path.display())
    } else {
        format!("cannot read {}: {e}", path.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_io::{DataThenFailReader, FailingReader, FailingWriter};
    use std::sync::Arc;

    #[test]
    fn print_reads_whole_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        std::fs::write(&path, "line one\nline two\n").unwrap();
        let mut out = Vec::new();
        print(&path, &mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "line one\nline two\n");
    }

    #[test]
    fn print_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut out = Vec::new();
        let err = print(&dir.path().join("nope.log"), &mut out).unwrap_err();
        assert!(err.contains("no log file"));
    }

    #[test]
    fn print_unreadable_file() {
        let dir = tempfile::tempdir().unwrap();
        // A directory is not readable as text.
        let mut out = Vec::new();
        let err = print(dir.path(), &mut out).unwrap_err();
        assert!(err.contains("cannot read"));
    }

    #[test]
    fn print_write_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        std::fs::write(&path, "data\n").unwrap();
        let mut writer = FailingWriter {
            fail_after: 0,
            calls: 0,
        };
        let err = print(&path, &mut writer).unwrap_err();
        assert!(err.contains("cannot write output"));
    }

    #[test]
    fn follow_writes_new_lines_then_stops() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let mut file = File::create(&path).unwrap();
        file.write_all(b"old line\n").unwrap(); // before the seek-to-end
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        // ONE helper thread: append the new line, let the follower's 200ms
        // poll cycle pick it up, then flip stop. The previous two-sleep
        // design (appender at +25ms, stopper at +450ms) raced on loaded
        // runners — an append landing before follow()'s seek-to-end is
        // skipped as "already at end" — and the appender's swallowed
        // result (`let _ =`) made a failed append look identical.
        let append_path = path.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // Give follow() (called immediately after this spawn) room to
            // open and seek to end BEFORE the append lands.
            std::thread::sleep(Duration::from_millis(100));
            use std::io::Write as _;
            let result = std::fs::OpenOptions::new()
                .append(true)
                .open(&append_path)
                .and_then(|mut f| f.write_all(b"new line\n").and_then(|_| f.flush()));
            tx.send(result).unwrap();
            // 700ms >= 3 full poll cycles: the follower has read the line
            // long before stop flips.
            std::thread::sleep(Duration::from_millis(700));
            stop_flag.store(true, Ordering::SeqCst);
        });
        let mut out = Vec::new();
        follow(&path, &mut out, &stop).unwrap();
        // The append must have succeeded — a swallowed error here is what
        // made the old failure mode indistinguishable from a product bug.
        rx.recv().unwrap().unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains("new line"), "got: {out}");
        assert!(!out.contains("old line"), "follow starts at end: {out}");
    }

    #[test]
    fn follow_stops_immediately_when_set() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        std::fs::write(&path, "x\n").unwrap();
        let stop = AtomicBool::new(true);
        let mut out = Vec::new();
        follow(&path, &mut out, &stop).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn follow_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let stop = AtomicBool::new(false);
        let mut out = Vec::new();
        let err = follow(&dir.path().join("nope.log"), &mut out, &stop).unwrap_err();
        assert!(err.contains("no log file"));
    }

    #[test]
    fn follow_reader_read_error() {
        let stop = AtomicBool::new(false);
        let mut reader = FailingReader {
            fail_after: 0,
            calls: 0,
        };
        let mut out = Vec::new();
        let err = follow_reader(&mut reader, &mut out, &stop).unwrap_err();
        assert!(err.contains("cannot read log"));
    }

    #[test]
    fn follow_reader_write_error() {
        let stop = AtomicBool::new(false);
        let mut reader = DataThenFailReader::new(b"hello\n");
        let mut writer = FailingWriter {
            fail_after: 0,
            calls: 0,
        };
        let err = follow_reader(&mut reader, &mut writer, &stop).unwrap_err();
        assert!(err.contains("cannot write output"));
    }

    #[test]
    fn follow_reader_flush_error() {
        let stop = AtomicBool::new(false);
        // Write succeeds (call 1), flush fails (call 2).
        let mut reader = DataThenFailReader::new(b"hello\n");
        let mut writer = FailingWriter {
            fail_after: 1,
            calls: 0,
        };
        let err = follow_reader(&mut reader, &mut writer, &stop).unwrap_err();
        assert!(err.contains("cannot write output"));
    }
}
