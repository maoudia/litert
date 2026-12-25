//! Read a reply aloud with the voice the system already has.

use std::io::Write;
use std::process::{Child, Command, Stdio};

/// The program that speaks what it reads on standard input, and its
/// arguments. The text never goes on the command line.
pub fn program(os: &str) -> (&'static str, &'static [&'static str]) {
    match os {
        "macos" => ("say", &["-f", "-"]),
        "windows" => (
            "powershell",
            &[
                "-NoProfile",
                "-Command",
                "Add-Type -AssemblyName System.Speech; \
                 (New-Object System.Speech.Synthesis.SpeechSynthesizer)\
                 .Speak([Console]::In.ReadToEnd())",
            ],
        ),
        _ => ("spd-say", &["--pipe-mode", "--wait"]),
    }
}

/// The user's own voice: the first line of `voice-command` in the state
/// folder, a program and its arguments split on spaces, that reads the text
/// on standard input (a Piper or Kokoro wrapper script, say).
pub fn custom(state_dir: &std::path::Path) -> Option<(&'static str, &'static [&'static str])> {
    let line = std::fs::read_to_string(state_dir.join("voice-command")).ok()?;
    // shortcut: no quoting, so a path with spaces needs a wrapper script;
    // leaked once at startup so the voice keeps its `&'static` shape.
    let line: &'static str = Box::leak(line.lines().next()?.trim().to_string().into_boxed_str());
    let mut words = line.split_whitespace();
    let program = words.next()?;
    Some((
        program,
        Box::leak(words.collect::<Vec<_>>().into_boxed_slice()),
    ))
}

/// What of a Markdown reply is worth hearing: no code, no markup signs.
pub fn plain(markdown: &str) -> String {
    let mut code = false;
    let mut said = String::new();
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            code = !code;
        } else if !code {
            let line = line.trim_start_matches(['#', '>', ' ']);
            said.extend(line.chars().filter(|c| !matches!(c, '*' | '`' | '|')));
            said.push('\n');
        }
    }
    said.trim().to_string()
}

/// A voice at work; dropping it stops it.
pub struct Voice(Child);

impl Voice {
    pub fn start(program: &str, args: &[&str], text: String) -> Result<Self, String> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot read aloud with {program}: {e}"))?;
        // A long reply must not block the window while the voice takes it in.
        let input = child.stdin.take();
        std::thread::spawn(move || input.map(|mut pipe| pipe.write_all(text.as_bytes())));
        Ok(Self(child))
    }

    pub fn done(&mut self) -> bool {
        !matches!(self.0.try_wait(), Ok(None))
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_system_has_a_voice_that_reads_standard_input() {
        assert_eq!(program("macos"), ("say", &["-f", "-"][..]));
        assert_eq!(program("windows").0, "powershell");
        assert_eq!(program("linux").0, "spd-say");
    }

    #[test]
    fn a_voice_command_file_replaces_the_system_voice() {
        let dir = std::env::temp_dir().join(format!("lmkit-voice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(custom(&dir), None);
        std::fs::write(dir.join("voice-command"), "piper-say --voice en  --fast\n").unwrap();
        assert_eq!(
            custom(&dir),
            Some(("piper-say", &["--voice", "en", "--fast"][..]))
        );
        std::fs::write(dir.join("voice-command"), "\n").unwrap();
        assert_eq!(custom(&dir), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn code_and_markup_are_not_read() {
        let reply = "## Title\n> **Bold** `word`\n```sh\nrm x\n```\nafter";
        assert_eq!(plain(reply), "Title\nBold word\nafter");
    }

    #[cfg(unix)]
    #[test]
    fn a_voice_ends_on_its_own_or_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let heard = dir.path().join("heard");
        let line = format!("cat > {}", heard.display());
        let mut voice = Voice::start("sh", &["-c", &line], "hello".into()).unwrap();
        let begun = std::time::Instant::now();
        while !voice.done() {
            assert!(begun.elapsed().as_secs() < 20, "the voice never ends");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(std::fs::read_to_string(&heard).unwrap(), "hello");
        let pid = dir.path().join("pid");
        let line = format!("echo $$ > {}; exec sleep 30", pid.display());
        let mut long = Voice::start("sh", &["-c", &line], String::new()).unwrap();
        while std::fs::read_to_string(&pid).map_or(true, |p| !p.ends_with('\n')) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!long.done());
        drop(long);
        let alive = Command::new("kill")
            .args(["-0", std::fs::read_to_string(&pid).unwrap().trim()])
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(!alive.success(), "the voice goes on after being stopped");
        let missing = Voice::start("/no/such/voice", &[], String::new());
        assert!(missing.err().unwrap().starts_with("cannot read aloud"));
    }
}
