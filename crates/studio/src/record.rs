//! Microphone capture through `ffmpeg`, as the 16 kHz mono WAV the model hears.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// The longest clip the audio encoder takes.
const MAX_SECONDS: &str = "30";

pub struct Recording {
    child: Child,
    pub path: PathBuf,
}

/// Apps started from the Finder have a minimal `PATH`.
fn ffmpeg() -> &'static str {
    ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .unwrap_or("ffmpeg")
}

fn input(os: &str) -> Result<[&'static str; 4], String> {
    match os {
        "macos" => Ok(["-f", "avfoundation", "-i", ":default"]),
        "linux" => Ok(["-f", "pulse", "-i", "default"]),
        _ => Err("voice recording works on macOS and Linux only".into()),
    }
}

pub fn start(dir: &Path, name: &str) -> Result<Recording, String> {
    capture(ffmpeg(), &input(std::env::consts::OS)?, dir, name)
}

pub(crate) fn capture(
    program: &str,
    input: &[&str],
    dir: &Path,
    name: &str,
) -> Result<Recording, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join(format!("{name}.wav"));
    let child = Command::new(program)
        .args(["-loglevel", "error", "-y"])
        .args(input)
        .args(["-ar", "16000", "-ac", "1", "-t", MAX_SECONDS])
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("voice needs ffmpeg (brew install ffmpeg): {e}"))?;
    Ok(Recording { child, path })
}

impl Recording {
    /// Finish the file. Blocks until `ffmpeg` has written it.
    pub fn stop(mut self) -> Result<PathBuf, String> {
        // A failed write means it already stopped at the time limit; fine.
        let _ = self.child.stdin.take().map(|mut s| s.write_all(b"q"));
        let out = self.child.wait_with_output().ok();
        let succeeded = out.as_ref().is_some_and(|o| o.status.success());
        if succeeded && std::fs::metadata(&self.path).is_ok_and(|m| m.len() > 44) {
            return Ok(self.path);
        }
        let stderr = out.map(|o| o.stderr).unwrap_or_default();
        let error = String::from_utf8_lossy(&stderr);
        Err(format!(
            "recording failed, check the microphone permission: {}",
            error.trim().lines().last().unwrap_or("no audio")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_wav_with_only_its_header_is_a_failed_recording() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.wav");
        std::fs::write(&path, [0u8; 44]).unwrap();
        let child = Command::new("true")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        assert!(Recording { child, path }.stop().is_err());
    }

    #[test]
    fn each_system_has_its_microphone_input() {
        assert_eq!(input("macos").unwrap()[1], "avfoundation");
        assert_eq!(input("linux").unwrap()[1], "pulse");
        assert!(input("windows").is_err());
        assert!(Path::new(ffmpeg()).exists() || ffmpeg() == "ffmpeg");
    }

    #[cfg(unix)]
    #[test]
    fn a_recording_that_cannot_start_or_finish_says_why() {
        // Neither call reaches a microphone.
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(start(file.path(), "a").is_err());
        let dir = tempfile::tempdir().unwrap();
        let err = capture("no-such-program", &[], dir.path(), "a")
            .err()
            .unwrap();
        assert!(err.starts_with("voice needs ffmpeg"), "{err}");
        let silent = ["-f", "lavfi", "-i", "no-such-source"];
        let recording = capture(ffmpeg(), &silent, dir.path(), "b").unwrap();
        let err = recording.stop().unwrap_err();
        assert!(
            err.starts_with("recording failed, check the microphone"),
            "{err}"
        );
    }

    /// A generated tone in real time stands in for the microphone.
    #[cfg(unix)]
    #[test]
    fn stopping_early_leaves_a_complete_wav() {
        let dir = tempfile::tempdir().unwrap();
        let tone = ["-re", "-f", "lavfi", "-i", "sine"];
        let recording = capture(ffmpeg(), &tone, dir.path(), "tone").unwrap();
        std::thread::sleep(std::time::Duration::from_secs(1));
        let wav = std::fs::read(recording.stop().unwrap()).unwrap();
        assert!(
            wav.starts_with(b"RIFF") && wav.len() > 8_000,
            "{}",
            wav.len()
        );
        // A finished header carries the real size, not a placeholder.
        let size = u32::from_le_bytes(wav[4..8].try_into().unwrap());
        assert_eq!(size as usize, wav.len() - 8);
    }
}
