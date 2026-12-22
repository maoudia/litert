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

fn input() -> Result<[&'static str; 4], String> {
    if cfg!(target_os = "macos") {
        Ok(["-f", "avfoundation", "-i", ":default"])
    } else if cfg!(target_os = "linux") {
        Ok(["-f", "pulse", "-i", "default"])
    } else {
        Err("voice recording works on macOS and Linux only".into())
    }
}

pub fn start(dir: &Path, name: &str) -> Result<Recording, String> {
    capture(&input()?, dir, name)
}

fn capture(input: &[&str], dir: &Path, name: &str) -> Result<Recording, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join(format!("{name}.wav"));
    let child = Command::new(ffmpeg())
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
        if let Some(mut stdin) = self.child.stdin.take() {
            // Already gone after the time limit, which is fine.
            let _ = stdin.write_all(b"q");
        }
        let out = self
            .child
            .wait_with_output()
            .map_err(|e| format!("recording failed: {e}"))?;
        let written = std::fs::metadata(&self.path).is_ok_and(|m| m.len() > 44);
        if out.status.success() && written {
            return Ok(self.path);
        }
        let error = String::from_utf8_lossy(&out.stderr);
        Err(format!(
            "recording failed, check the microphone permission: {}",
            error.trim().lines().last().unwrap_or("no audio")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A generated tone in real time stands in for the microphone.
    #[test]
    fn stopping_early_leaves_a_complete_wav() {
        if Command::new(ffmpeg()).arg("-version").output().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let tone = ["-re", "-f", "lavfi", "-i", "sine"];
        let recording = capture(&tone, dir.path(), "tone").unwrap();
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
