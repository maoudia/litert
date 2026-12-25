//! A real terminal: a shell, or `ssh`, on a pseudo-terminal. The user types
//! into it directly; the model's approved commands are typed into the same
//! one, so both see the same folder, variables and remote host.
//!
//! A shell can be asked to mark where each command starts and ends
//! ([`Term::integrate`]). A mark is an escape sequence terminals ignore; it
//! carries a secret of this terminal, so a program's output cannot forge one.

use std::collections::VecDeque;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

/// Lines kept above the screen.
const SCROLLBACK: usize = 5000;
/// Kept of a command's raw output; the start of a longer one is dropped.
const CAPTURE: usize = 100_000;
/// Commands remembered.
const REPORTS: usize = 100;
/// Typed hosts remembered.
const RECENT: usize = 8;
/// Empties the screen and what scrolled away, in the notation of `printf`.
const CLEAR: &str = r"\033[H\033[2J\033[3J";
/// How long a shell at its prompt has to start marking its commands, and one
/// that still reads its profile.
const SETUP: Duration = Duration::from_secs(8);
const FIRST_SETUP: Duration = Duration::from_secs(20);

/// A command and what it gave back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub command: String,
    pub output: String,
    /// `None` while it runs.
    pub status: Option<i32>,
}

/// A screen measure; it is never nothing.
fn measure(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}

/// The row a shell is asked from, which the setup clears back to. A shell
/// started just now has nothing above its prompt to keep.
fn asked_row(first: bool, row: u16) -> Option<u16> {
    (!first).then_some(row)
}

/// Rows and columns.
pub fn size(screen: &vt100::Screen) -> (u16, u16) {
    let (rows, cols) = screen.size();
    (rows.get(), cols.get())
}

/// How far the shell is with marking its commands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Setup {
    Off,
    Asked,
    Refused,
    On,
}

struct State {
    screen: vt100::Parser,
    /// Raw output since the last mark.
    capture: Vec<u8>,
    /// How much of `capture` is known to hold no mark.
    searched: usize,
    command: String,
    /// A command was typed or started, and has not ended.
    running: bool,
    /// Its output has begun: the echo of the typed line is over.
    started: bool,
    /// Its whole output, once only the shell's own prompt follows.
    printed: Option<String>,
    reports: VecDeque<Report>,
    /// Commands ended so far, dropped ones included.
    ended: u64,
    folder: String,
    setup: Setup,
    /// The row where the shell was asked; `None` clears the screen instead.
    asked_at: Option<u16>,
    closed: bool,
    /// Passwords typed through the app's form, kept out of every report in
    /// case the program that asked echoes them.
    hidden: Vec<String>,
}

impl State {
    /// `text` without the passwords that were typed.
    fn scrub(&self, text: String) -> String {
        self.hidden
            .iter()
            .fold(text, |text, secret| text.replace(secret, "••••"))
    }

    /// What tidies the screen after the setup, in the notation of `printf`.
    fn tidy(&self) -> String {
        let Some(top) = self.asked_at else {
            return CLEAR.to_string();
        };
        let row = self.screen.screen().cursor_position().0;
        r"\033[A".repeat(row.saturating_sub(top).into()) + r"\r\033[J"
    }

    fn finish(&mut self, status: i32) {
        if !self.running {
            return;
        }
        let output = self.printed.take();
        let output = self.scrub(output.unwrap_or_else(|| plain(&self.capture)));
        self.reports.push_back(Report {
            command: std::mem::take(&mut self.command),
            output,
            status: Some(status),
        });
        if self.reports.len() > REPORTS {
            self.reports.pop_front();
        }
        self.ended += 1;
        self.running = false;
        self.started = false;
    }

    /// Act on a mark; `capture` holds what came before it.
    fn mark(&mut self, mark: &str) {
        let (kind, rest) = mark.split_once(';').unwrap_or((mark, ""));
        match kind {
            "refused" => self.setup = Setup::Refused,
            // A command the app typed begins.
            "go" => self.started = true,
            // The shell begins one, whoever typed it.
            "run" => {
                if !self.running {
                    self.command = rest.trim().to_string();
                    self.running = true;
                }
                self.started = true;
            }
            "eol" => self.printed = Some(plain(&self.capture)),
            // The end of one, with the folder when the shell says it.
            _ => {
                let (status, folder) = rest.split_once(';').unwrap_or((rest, ""));
                self.finish(status.parse().unwrap_or(-1));
                self.printed = None;
                if !folder.is_empty() {
                    self.setup = Setup::On;
                    self.folder = folder.to_string();
                }
            }
        }
    }

    /// Whether the app may type now.
    fn free(&self) -> Result<(), String> {
        let why = if self.closed {
            "the terminal has ended"
        } else if self.screen.screen().alternate_screen() {
            "a full-screen program is open in the terminal"
        } else if self.asks() {
            "the terminal waits for an answer from the user"
        } else {
            return Ok(());
        };
        Err(why.into())
    }

    /// The cursor follows a question of `ssh` or `sudo`.
    fn asks(&self) -> bool {
        self.password_question().is_some()
            || self
                .question()
                .to_lowercase()
                .ends_with("(yes/no/[fingerprint])?")
    }

    /// The line the cursor is on, up to the cursor.
    fn question(&self) -> String {
        let screen = self.screen.screen();
        let (row, col) = screen.cursor_position();
        // A long question goes over several rows.
        let first = (0..row).rev().take_while(|r| screen.row_wrapped(*r)).last();
        let line = screen.contents_between(first.unwrap_or(row), 0, row, col);
        line.trim_end().to_string()
    }

    /// The question, when it wants a password or a passphrase.
    fn password_question(&self) -> Option<String> {
        let line = self.question();
        let low = line.to_lowercase();
        let asks = low.ends_with("password:")
            || (low.contains("[sudo]") || low.contains("passphrase")) && low.ends_with(':');
        asks.then_some(line)
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    /// Goes up with every change of the screen.
    version: AtomicU64,
    /// Only this terminal's shells know it.
    secret: String,
    writer: Mutex<Box<dyn Write + Send>>,
}

impl Shared {
    fn write(&self, bytes: &[u8]) {
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = writer.write_all(bytes).and_then(|()| writer.flush());
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn touch(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
        self.changed.notify_all();
    }

    /// The program's output, as it comes.
    fn take_in(&self, bytes: &[u8]) {
        let mut state = self.lock();
        state.screen.process(bytes);
        state.capture.extend_from_slice(bytes);
        while let Some((at, text, end)) = self.next_mark(&mut state) {
            let rest = state.capture.split_off(end + 1);
            let mark = String::from_utf8_lossy(&state.capture[text..end]).into_owned();
            state.capture.truncate(at);
            if mark == "ready" {
                // However late: the shell waits for this line.
                let script = script(&self.secret, &state.tidy());
                self.write(format!("{script}\n").as_bytes());
            } else {
                state.mark(&mark);
            }
            state.capture = rest;
            state.searched = 0;
        }
        if state.capture.len() > CAPTURE {
            let cut = state.capture.len() - CAPTURE / 2;
            state.capture.drain(..cut);
            state.searched = state.searched.saturating_sub(cut);
        }
        drop(state);
        self.touch();
    }

    /// Where the next whole mark, its text and its end are.
    fn next_mark(&self, state: &mut State) -> Option<(usize, usize, usize)> {
        let start = format!("\x1b]777;{};", self.secret).into_bytes();
        let found = state.capture[state.searched..]
            .windows(start.len())
            .position(|w| w == start);
        let Some(at) = found.map(|at| at + state.searched) else {
            // The end may be the first half of one.
            let known = state.capture.len().saturating_sub(start.len());
            state.searched = state.searched.max(known);
            return None;
        };
        state.searched = at;
        let text = at + start.len();
        let end = state.capture[text..].iter().position(|b| *b == 7)?;
        Some((at, text, text + end))
    }

    fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        state.finish(-1);
        drop(state);
        self.touch();
    }

    /// Wait until `done`, at most `limit`.
    fn wait(&self, limit: Duration, done: impl Fn(&State) -> bool) -> MutexGuard<'_, State> {
        let started = Instant::now();
        let mut state = self.lock();
        while !done(&state) {
            let Some(left) = limit.checked_sub(started.elapsed()) else {
                break;
            };
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        state
    }
}

/// The commands of a `bash` or `zsh` history file, newest first, each once.
pub fn history_of(text: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    text.lines()
        .rev()
        // `zsh` may put the time before the command, `bash` on its own line.
        .map(|line| match line.strip_prefix(": ") {
            Some(timed) => timed.split_once(';').map_or(line, |(_, command)| command),
            None => line,
        })
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        // Not the app's own marks, which the user never typed.
        .filter(|line| !line.contains(r"\033]777;"))
        .filter(|line| seen.insert(line.to_string()))
        .map(str::to_string)
        .collect()
}

/// Text without terminal codes.
fn plain(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut chars = text.chars().peekable();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                // Colours and cursor moves end at a letter.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // Titles and the like end at a bell or `ESC \`.
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' || (c == '\x1b' && chars.next() == Some('\\')) {
                            break;
                        }
                    }
                }
                Some('(' | ')') => {
                    chars.next();
                }
                _ => {}
            },
            '\n' | '\t' => out.push(c),
            // A progress bar writes over its own line: the last one is kept.
            '\r' if !matches!(chars.peek(), None | Some('\r' | '\n' | '\x1b')) => {
                out.truncate(out.rfind('\n').map_or(0, |at| at + 1));
            }
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Quote for a POSIX shell.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The line to type for `command`: it marks its start and its end. One that
/// would swallow what follows it goes through `eval`.
fn line(command: &str, secret: &str) -> String {
    let command = if command.ends_with(['&', ';']) || command.contains(['\n', '#']) {
        format!("eval {}", quote(command))
    } else {
        command.to_string()
    };
    format!(
        "printf '\\033]777;{secret};go\\007'; {command}; \
         printf '\\033]777;{secret};end;%s\\007' \"$?\""
    )
}

/// The line that has a shell read the script without showing it. A shell
/// other than bash and zsh stays as it is.
fn ask(secret: &str) -> String {
    format!(
        " [ -n \"$BASH_VERSION$ZSH_VERSION\" ]&&stty -echo&&\
         printf '\\033]777;{secret};ready\\007'&&IFS= read -r __lm;stty echo;eval \"$__lm\""
    )
}

/// What marks each command from then on, for as long as the shell runs. It
/// changes nothing on the disk. One line, short enough for a terminal's own
/// line buffer (1024 bytes on macOS). It prints `tidy` last.
fn script(secret: &str, tidy: &str) -> String {
    // shortcut: bash takes the command's text from its history, so one kept
    // out of it (typed after a space) shows as the one before; use a DEBUG
    // trap if that matters.
    let hooks = r#"__lm(){ printf '\033]777;SECRET;%s\007' "$1";};__lm_end(){ __lm_s=$?;__lm "end;$__lm_s;$PWD";return $__lm_s;};__lm_txt(){ tr -d '\000-\010\013-\037';};if [ -n "$ZSH_VERSION" ];then __lm_go(){ __lm "run;$(printf %s "$1"|__lm_txt)";};[ -n "$__lm_on" ]||{ precmd_functions=(__lm_end $precmd_functions);preexec_functions+=(__lm_go);PROMPT_EOL_MARK="%{$(__lm eol)%}${PROMPT_EOL_MARK-%B%S%#%s%b}";};__lm_on=1;elif [ "${BASH_VERSINFO[0]}${BASH_VERSINFO[1]}" -ge 44 ];then __lm_go(){ __lm "run;$(HISTTIMEFORMAT= history 1|sed '1s/^ *[0-9]*[* ] *//'|__lm_txt)";};[ -n "${__lm_on-}" ]||{ PS0='$(__lm_go)'"${PS0-}";PROMPT_COMMAND="__lm_end${PROMPT_COMMAND:+;$PROMPT_COMMAND}";};__lm_on=1;else __lm refused;fi"#
        .replace("SECRET", secret);
    format!("{hooks};printf '{tidy}'")
}

/// The hosts named in `~/.ssh/config`, without the patterns.
pub fn hosts(home: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(home.join(".ssh/config")).unwrap_or_default();
    let mut hosts: Vec<String> = Vec::new();
    for line in text.lines() {
        let mut words = line.split(|c: char| c.is_whitespace() || c == '=');
        let mut words = words.by_ref().filter(|w| !w.is_empty());
        if !words.next().is_some_and(|w| w.eq_ignore_ascii_case("host")) {
            continue;
        }
        for name in words.take_while(|w| !w.starts_with('#')) {
            if !name.contains(['*', '?', '!']) && !hosts.iter().any(|h| h == name) {
                hosts.push(name.to_string());
            }
        }
    }
    hosts
}

/// The arguments of `ssh` for what the user typed: `host`, `user@host` or
/// `user@host:port`.
fn target(host: &str) -> Result<Vec<String>, String> {
    // A leading dash would be read as an option of `ssh`.
    if host.is_empty() || host.starts_with('-') || host.contains(char::is_whitespace) {
        return Err(format!("\"{host}\" is not a host name"));
    }
    Ok(match host.split_once(':') {
        Some((name, port)) if !name.is_empty() && port.parse::<u16>().is_ok() => {
            ["-p", port, "--", name].map(String::from).into()
        }
        _ => ["--", host].map(String::from).into(),
    })
}

fn recent_file(dir: &Path) -> PathBuf {
    dir.join("hosts")
}

/// The hosts the user typed, newest first.
pub fn recent(dir: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(recent_file(dir)).unwrap_or_default();
    text.lines().map(String::from).collect()
}

/// Put `host` first among the typed ones, or take it out.
pub fn remember(dir: &Path, host: &str, keep: bool) {
    let mut hosts = recent(dir);
    hosts.retain(|h| h != host);
    if keep {
        hosts.insert(0, host.to_string());
        hosts.truncate(RECENT);
    }
    // Only a convenience: the terminal works without the list.
    let _ = std::fs::write(recent_file(dir), hosts.join("\n"));
}

/// A folder only the user can open, for the socket that lets file transfers
/// use the terminal's connection. Windows' `ssh` has no such thing.
fn private_folder(secret: &str) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let folder = std::env::temp_dir().join(format!("lmkit-{secret}"));
        let made = std::fs::DirBuilder::new().mode(0o700).create(&folder);
        made.ok().map(|()| folder)
    }
    #[cfg(not(unix))]
    {
        let _ = secret;
        None
    }
}

/// The options of `ssh` to open the connection behind `socket`, or to use it.
fn shared_connection(socket: Option<&Path>, opens: &str) -> Vec<String> {
    let options = socket.map(|socket| {
        [
            format!("-oControlMaster={opens}"),
            "-oControlPersist=no".to_string(),
            format!("-oControlPath={}", socket.display()),
        ]
    });
    options.into_iter().flatten().collect()
}

pub struct Term {
    /// The host, or `this computer`.
    pub name: String,
    /// What `ssh` was asked for; `None` on this computer.
    pub host: Option<String>,
    socket: Option<PathBuf>,
    shared: Arc<Shared>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
}

/// The user's shell, if it is one whose `$?` means the exit status.
fn shell(chosen: Option<String>) -> String {
    chosen
        .filter(|s| {
            ["/bash", "/zsh", "/sh"]
                .iter()
                .any(|name| s.ends_with(name))
        })
        .unwrap_or_else(|| "/bin/sh".into())
}

/// A name no one can guess.
pub fn secret() -> String {
    let random = || std::hash::RandomState::new().build_hasher().finish();
    format!("{:016x}", random())
}

impl Term {
    /// The user's shell on this computer, starting in `folder`.
    pub fn local(folder: PathBuf) -> Result<Arc<Self>, String> {
        if !folder.is_dir() {
            return Err(format!(
                "cannot start a shell: {} is not a folder",
                folder.display()
            ));
        }
        let mut command = CommandBuilder::new(shell(std::env::var("SHELL").ok()));
        command.arg("-il");
        command.cwd(folder);
        command.env("PATH", crate::tools::login_path());
        Self::spawn(None, None, secret(), command)
    }

    /// A terminal on `host`; `ssh` asks for whatever it needs in it.
    pub fn ssh(host: &str) -> Result<Arc<Self>, String> {
        let host = host.trim();
        let target = target(host)?;
        let secret = secret();
        let socket = private_folder(&secret).map(|folder| folder.join("s"));
        let mut command = CommandBuilder::new("ssh");
        command.args(["-o", "ConnectTimeout=15", "-o", "ServerAliveInterval=30"]);
        command.args(shared_connection(socket.as_deref(), "yes"));
        command.args(target);
        Self::spawn(Some(host.to_string()), socket, secret, command)
    }

    fn spawn(
        host: Option<String>,
        socket: Option<PathBuf>,
        secret: String,
        mut command: CommandBuilder,
    ) -> Result<Arc<Self>, String> {
        command.env("TERM", "xterm-256color");
        let start = PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        };
        let opened = native_pty_system().openpty(start).and_then(|pair| {
            let reader = pair.master.try_clone_reader()?;
            let writer = pair.master.take_writer()?;
            let child = pair.slave.spawn_command(command)?;
            // Only the program keeps the other side, so its end is seen.
            Ok((pair.master, reader, writer, child))
        });
        let (master, mut reader, writer, mut child) =
            opened.map_err(|e| format!("cannot start a shell: {e}"))?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                screen: vt100::Parser::new(measure(start.rows), measure(start.cols), SCROLLBACK),
                capture: Vec::new(),
                searched: 0,
                command: String::new(),
                running: false,
                started: false,
                printed: None,
                reports: VecDeque::new(),
                ended: 0,
                folder: String::new(),
                setup: Setup::Off,
                asked_at: None,
                closed: false,
                hidden: Vec::new(),
            }),
            changed: Condvar::new(),
            version: AtomicU64::new(0),
            secret,
            writer: Mutex::new(writer),
        });
        let killer = child.clone_killer();
        let read = shared.clone();
        std::thread::spawn(move || {
            let mut chunk = [0; 4096];
            while let Ok(n @ 1..) = reader.read(&mut chunk) {
                read.take_in(&chunk[..n]);
            }
            let _ = child.wait();
            read.close();
        });
        Ok(Arc::new(Self {
            name: host.clone().unwrap_or_else(|| "this computer".into()),
            host,
            socket,
            shared,
            master: Mutex::new(master),
            killer: Mutex::new(killer),
        }))
    }

    /// What the user typed. It brings the screen back to the newest lines.
    pub fn send(&self, bytes: &[u8]) {
        {
            let mut state = self.shared.lock();
            state.screen.screen_mut().set_scrollback(0);
            // Ctrl-C drops the whole line, end mark included. A shell that
            // marks its commands says itself how this one ended.
            if bytes == [3] && state.setup != Setup::On {
                state.finish(130);
            }
        }
        self.shared.write(bytes);
        self.shared.touch();
    }

    /// Text put in at once, marked as pasted when the program asks for that.
    pub fn paste(&self, text: &str) {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let marked = self.shared.lock().screen.screen().bracketed_paste();
        if marked {
            let text = text.replace('\x1b', "");
            self.send(format!("\x1b[200~{text}\x1b[201~").as_bytes());
        } else {
            self.send(text.as_bytes());
        }
    }

    /// Put `command` at the prompt for the user to change or start: nothing
    /// runs until they press Enter.
    pub fn propose(&self, command: &str) {
        let state = self.shared.lock();
        if state.running || state.free().is_err() {
            return;
        }
        drop(state);
        self.send(b"\x15");
        self.paste(&command.replace('\n', " "));
    }

    pub fn resize(&self, rows: u16, cols: u16) {
        let (rows, cols) = (rows.max(2), cols.max(10));
        {
            let mut state = self.shared.lock();
            if size(state.screen.screen()) == (rows, cols) {
                return;
            }
            state
                .screen
                .screen_mut()
                .set_size(measure(rows), measure(cols));
        }
        let master = self.master.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        self.shared.touch();
    }

    /// Look back (positive) or forward through what scrolled away.
    pub fn scroll(&self, lines: isize) {
        let mut state = self.shared.lock();
        let at = state.screen.screen().scrollback();
        state
            .screen
            .screen_mut()
            .set_scrollback(at.saturating_add_signed(lines));
        drop(state);
        self.shared.touch();
    }

    pub fn with_screen<T>(&self, read: impl FnOnce(&vt100::Screen) -> T) -> T {
        read(self.shared.lock().screen.screen())
    }

    pub fn version(&self) -> u64 {
        self.shared.version.load(Ordering::SeqCst)
    }

    /// Have the shell in front, which may be one reached by typing `ssh`,
    /// mark its commands. Nothing is installed: it ends with the shell.
    /// `first` is for a shell just started: the screen has nothing to keep.
    pub fn integrate(&self, first: bool) -> Result<(), String> {
        let before = {
            let mut state = self.shared.lock();
            state.free()?;
            let row = state.screen.screen().cursor_position().0;
            state.asked_at = asked_row(first, row);
            std::mem::replace(&mut state.setup, Setup::Asked)
        };
        self.shared
            .write(format!("\x15{}\r", ask(&self.shared.secret)).as_bytes());
        let limit = if first { FIRST_SETUP } else { SETUP };
        let done = |s: &State| s.setup != Setup::Asked || s.closed;
        let mut state = self.shared.wait(limit, done);
        let why = match state.setup {
            Setup::On => {
                drop(state);
                // The prompt itself is still being drawn.
                std::thread::sleep(Duration::from_millis(200));
                return Ok(());
            }
            Setup::Refused => "this needs zsh, or bash 4.4 or newer",
            _ => "no answer: this needs bash or zsh, at its prompt",
        };
        state.setup = before;
        Err(why.into())
    }

    /// Whether the shell marks its commands.
    pub fn integrated(&self) -> bool {
        self.shared.lock().setup == Setup::On
    }

    /// Type `command` and keep what it prints; [`Term::wait`] takes the
    /// number returned. Refused while something else has the keyboard.
    pub fn run(&self, command: &str) -> Result<u64, String> {
        let command = command.trim();
        let (number, marked, pasted) = {
            let mut state = self.shared.lock();
            if state.running {
                return Err("a command is still running".into());
            }
            state.free()?;
            if state.setup == Setup::Asked {
                return Err("the shell is still being set up".into());
            }
            state.screen.screen_mut().set_scrollback(0);
            state.command = command.to_string();
            state.capture.clear();
            state.searched = 0;
            state.printed = None;
            state.running = true;
            state.started = false;
            let pasted = state.screen.screen().bracketed_paste();
            (state.ended, state.setup == Setup::On, pasted)
        };
        let typed = match marked {
            true if command.contains('\n') => format!("eval {}", quote(command)),
            true => command.to_string(),
            false => line(command, &self.shared.secret),
        };
        // An escape would end the paste early, or be a key of its own.
        let mut typed = typed.replace('\x1b', "");
        if pasted {
            typed = format!("\x1b[200~{typed}\x1b[201~");
        }
        // Ctrl-U first: nothing half-typed joins the command.
        self.shared.write(format!("\x15{typed}\r").as_bytes());
        Ok(number)
    }

    /// The command `run` gave this number, once it has ended, or as it
    /// stands after `limit`.
    pub fn wait(&self, number: u64, limit: Duration) -> Report {
        let state = self.shared.wait(limit, |s| s.ended > number);
        if state.ended <= number {
            let output = if state.started {
                state.scrub(plain(&state.capture))
            } else {
                String::new()
            };
            return Report {
                command: state.command.clone(),
                output,
                status: None,
            };
        }
        let back = (state.ended - number) as usize;
        let at = state.reports.len().saturating_sub(back);
        state.reports.get(at).cloned().unwrap_or_default()
    }

    /// The commands that ended, oldest first.
    pub fn reports(&self) -> Vec<Report> {
        self.shared.lock().reports.iter().cloned().collect()
    }

    /// Whether the login over SSH is through: the shared connection answers.
    fn logged_in(&self, ssh: &str) -> bool {
        let Some(target) = self.host.as_deref().and_then(|h| target(h).ok()) else {
            return false;
        };
        self.socket.is_some()
            && Command::new(ssh)
                .args(["-O", "check"])
                .args(shared_connection(self.socket.as_deref(), "no"))
                .args(target)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
    }

    /// Nothing is asked and no full-screen program has the screen.
    pub fn quiet(&self) -> bool {
        let state = self.shared.lock();
        !state.closed && !state.screen.screen().alternate_screen() && !state.asks()
    }

    /// Track commands on a host without being told to: once `ready` says the
    /// login is through and the screen has stood still for `pause`.
    fn capture_once_ready(&self, ready: impl Fn(&Self) -> bool, pause: Duration) {
        for _ in 0..120 {
            if self.closed() || self.integrated() {
                return;
            }
            let before = self.version();
            std::thread::sleep(pause);
            if ready(self) && self.quiet() && self.version() == before {
                // A shell that refuses still runs commands; the button stays.
                let _ = self.integrate(false);
                return;
            }
        }
    }

    /// [`Term::capture_once_ready`], on the side, for a shell on a host.
    pub fn capture_after_login(self: &Arc<Self>) {
        if self.host.is_some() {
            let term = self.clone();
            std::thread::spawn(move || {
                term.capture_once_ready(|t| t.logged_in("ssh"), Duration::from_secs(1))
            });
        }
    }

    /// What `ssh` or `sudo` asks, while it waits for a password.
    pub fn password_prompt(&self) -> Option<String> {
        let state = self.shared.lock();
        state.password_question().filter(|_| !state.closed)
    }

    /// Type a password at the question. Nothing else keeps it.
    pub fn answer_password(&self, secret: &str) {
        if !secret.is_empty() {
            self.shared.lock().hidden.push(secret.to_string());
        }
        self.send(format!("{secret}\r").as_bytes());
    }

    /// [`Term::wait`], for longer while the user is asked for a password.
    pub fn wait_for_user(&self, number: u64, limit: Duration) -> Report {
        (1..5).fold(self.wait(number, limit), |report, _| {
            if report.status.is_none() && self.password_prompt().is_some() {
                self.wait(number, limit)
            } else {
                report
            }
        })
    }

    /// How many commands have ended: it tells a new one from the last.
    pub fn ended(&self) -> u64 {
        self.shared.lock().ended
    }

    /// The command that runs now.
    pub fn running(&self) -> Option<String> {
        let state = self.shared.lock();
        state.running.then(|| state.command.clone())
    }

    /// The shell's folder, or nothing when it has not said.
    pub fn folder(&self) -> String {
        self.shared.lock().folder.clone()
    }

    pub fn closed(&self) -> bool {
        self.shared.lock().closed
    }

    /// A process that runs `script` where the terminal is, apart from it. On
    /// a host it goes through the terminal's connection, so nothing is asked.
    pub fn aside(&self, script: &str) -> Command {
        let Some(target) = self.host.as_deref().and_then(|h| target(h).ok()) else {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            return command;
        };
        let mut command = Command::new("ssh");
        command.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=15"]);
        command.args(shared_connection(self.socket.as_deref(), "no"));
        // The login shell there may not be a POSIX one.
        command
            .args(target)
            .arg(format!("exec sh -c {}", quote(script)));
        command
    }

    /// Hang the terminal up; what runs in it is told so.
    pub fn close(&self) {
        let mut killer = self.killer.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = killer.kill();
        self.shared.close();
        if let Some(folder) = self.socket.as_deref().and_then(Path::parent) {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

#[cfg(all(test, unix))]
impl Term {
    /// A terminal that only echoes, for the tests that say what it prints.
    pub fn asleep(host: Option<&str>) -> Arc<Self> {
        let mut command = CommandBuilder::new("/bin/sleep");
        command.arg("60");
        Self::spawn(host.map(String::from), None, "s3".into(), command).unwrap()
    }

    pub fn prints(&self, text: &str) {
        self.shared.take_in(text.as_bytes());
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const SOON: Duration = Duration::from_secs(20);

    fn ran(term: &Term, command: &str) -> Report {
        let number = term.run(command).unwrap();
        term.wait(number, SOON)
    }

    /// A plain shell: no profile of the person running the tests.
    fn plain_shell(args: &[&str]) -> Arc<Term> {
        program("/bin/sh", args)
    }

    fn program(path: &str, args: &[&str]) -> Arc<Term> {
        let mut command = CommandBuilder::new(path);
        command.args(args);
        command.env("PS1", "$ ");
        command.env_remove("PROMPT_COMMAND");
        Term::spawn(None, None, "s3".into(), command).unwrap()
    }

    #[track_caller]
    fn until(term: &Term, done: impl Fn(&Term) -> bool) {
        let started = Instant::now();
        while !done(term) {
            assert!(
                started.elapsed() < SOON,
                "the terminal never got there: {}",
                term.with_screen(vt100::Screen::contents)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn shows(term: &Term, text: &str) -> bool {
        term.with_screen(|s| s.contents()).contains(text)
    }

    #[test]
    fn hosts_come_from_the_ssh_config() {
        let home = tempfile::tempdir().unwrap();
        assert!(hosts(home.path()).is_empty());
        std::fs::create_dir(home.path().join(".ssh")).unwrap();
        std::fs::write(
            home.path().join(".ssh/config"),
            "Host web db # both\n  User x\nhost=web\nHost *.internal !no\n#Host gone\n",
        )
        .unwrap();
        assert_eq!(hosts(home.path()), ["web", "db"]);
    }

    #[test]
    fn what_cannot_be_opened_says_why() {
        for host in ["", "  ", "-oProxyCommand=x", "a b"] {
            let err = Term::ssh(host).err().unwrap();
            assert!(err.contains("not a host name"), "{err}");
        }
        let err = Term::local("/no/such/folder".into()).err().unwrap();
        assert!(err.contains("not a folder"), "{err}");
        let missing = CommandBuilder::new("/no/such/shell");
        let err = Term::spawn(None, None, "s3".into(), missing).err().unwrap();
        assert!(err.contains("cannot start a shell"), "{err}");
    }

    #[test]
    fn what_ssh_says_is_on_its_screen() {
        // `.invalid` never resolves.
        let term = Term::ssh("lmkit-test.invalid").unwrap();
        until(&term, Term::closed);
        let said = term.with_screen(vt100::Screen::contents);
        assert!(said.contains("lmkit-test.invalid"), "{said:?}");
    }

    #[test]
    fn only_shells_that_report_a_status_are_used() {
        assert_eq!(shell(Some("/bin/zsh".into())), "/bin/zsh");
        assert_eq!(shell(Some("/opt/bin/bash".into())), "/opt/bin/bash");
        assert_eq!(shell(Some("/usr/bin/fish".into())), "/bin/sh");
        assert_eq!(shell(None), "/bin/sh");
    }

    #[test]
    fn a_typed_line_marks_itself_and_hard_endings_go_through_eval() {
        assert_eq!(
            line("ls -l", "s3"),
            "printf '\\033]777;s3;go\\007'; ls -l; printf '\\033]777;s3;end;%s\\007' \"$?\""
        );
        assert!(line("sleep 1 &", "").contains("; eval 'sleep 1 &';"));
        assert!(line("echo # no", "").contains("; eval 'echo # no';"));
        assert!(line("a\nb", "").contains("; eval 'a\nb';"));
        // macOS cuts a longer line in its terminal driver.
        assert!(script(&secret(), CLEAR).len() < 1000);
        assert_ne!(secret(), secret());
    }

    #[test]
    fn terminal_codes_are_taken_out_of_a_report() {
        let raw = b"\x1b[1;31mred\x1b[0m\ttab\x1b]0;title\x07\x1b]8;;u\x1b\\x\x1b(B\x1b=\r\n";
        assert_eq!(plain(raw), "red\ttabx\n");
        // Only the last state of a progress bar counts.
        assert_eq!(plain(b"a\r\n10%\r20%\r100%\r\r\nb\r"), "a\n100%\nb");
    }

    #[test]
    fn a_host_may_carry_a_port() {
        assert_eq!(
            target("me@box:2222").unwrap(),
            ["-p", "2222", "--", "me@box"]
        );
        for whole in ["box", "me@box", "::1", ":22", "box:x"] {
            assert_eq!(target(whole).unwrap(), ["--", whole]);
        }
    }

    #[test]
    fn typed_hosts_are_kept_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        assert!(recent(dir.path()).is_empty());
        for n in 0..12 {
            remember(dir.path(), &format!("h{n}"), true);
        }
        remember(dir.path(), "h9", true);
        assert_eq!(recent(dir.path()).len(), RECENT);
        assert_eq!(recent(dir.path())[..3], ["h9", "h11", "h10"]);
        remember(dir.path(), "h9", false);
        assert_eq!(recent(dir.path())[0], "h11");
    }

    /// A shell that waits, with what a program would write put in by hand.
    fn told(chunks: &[&str]) -> Arc<Term> {
        let term = Term::asleep(None);
        for chunk in chunks {
            term.prints(chunk);
        }
        term
    }

    #[test]
    fn marks_make_reports_wherever_they_are_cut_and_none_can_be_forged() {
        let whole = "$ \x1b]777;s3;run;  ls\x07one\r\n\x1b]777;s3;eol\x07%   \r\
                     \x1b]777;s3;end;2;/srv\x07$ ";
        let term = told(&[]);
        for cut in 0..whole.len() {
            term.prints(&whole[..cut]);
            term.prints(&whole[cut..]);
            let report = Report {
                command: "ls".into(),
                output: "one\n".into(),
                status: Some(2),
            };
            assert_eq!(term.reports().last(), Some(&report), "cut at {cut}");
            assert_eq!(term.reports().len(), cut + 1);
            assert_eq!(term.folder(), "/srv");
            assert!(term.integrated() && term.running().is_none());
        }
        let forged = "\x1b]777;s4;run;rm -rf\x07\x1b]777;s4;end;0;/\x07";
        let term = told(&[forged]);
        assert!(term.reports().is_empty() && !term.integrated());
        // An end with no beginning is only a prompt.
        let term = told(&["\x1b]777;s3;end;0;/a;b\x07"]);
        assert!(term.reports().is_empty());
        assert_eq!(term.folder(), "/a;b");
        let term = told(&["\x1b]777;s3;run;x\x07\x1b]777;s3;end;?\x07"]);
        assert_eq!(term.reports()[0].status, Some(-1));
    }

    #[test]
    fn only_the_last_commands_are_kept() {
        let one = |n: usize| format!("\x1b]777;s3;run;c{n}\x07\x1b]777;s3;end;0;/\x07");
        let all: Vec<String> = (0..REPORTS + 5).map(one).collect();
        let term = told(&all.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(term.reports().len(), REPORTS);
        assert_eq!(term.reports()[0].command, "c5");
        // A number whose command was dropped gives the oldest kept.
        assert_eq!(term.wait(104, SOON).command, "c104");
        assert_eq!(term.wait(5, SOON).command, "c5");
    }

    #[test]
    fn a_shell_started_now_has_nothing_to_clear_back_to() {
        assert_eq!(asked_row(false, 4), Some(4));
        assert_eq!(asked_row(true, 4), None);
    }

    #[test]
    fn a_mark_is_taken_out_and_the_rest_is_kept_whole() {
        let term = told(&["\x1b]777;s3;run;x\x07zz"]);
        assert_eq!(term.shared.lock().capture, b"zz");
    }

    #[test]
    fn output_is_a_change_and_the_capture_is_bounded() {
        let term = told(&[]);
        let before = term.version();
        term.prints("z");
        assert!(term.version() > before, "output is a change");
        term.prints(&"x".repeat(CAPTURE - 1));
        assert_eq!(term.shared.lock().capture.len(), CAPTURE);
        term.prints("y");
        assert_eq!(term.shared.lock().capture.len(), CAPTURE / 2);
    }

    #[test]
    fn only_ctrl_c_ends_a_command_on_a_shell_that_cannot_mark() {
        let term = Term::asleep(None);
        let number = term.run("sleep 60").unwrap();
        term.send(b"x");
        assert!(
            term.wait(number, Duration::from_millis(100))
                .status
                .is_none()
        );
        term.send(&[3]);
        assert_eq!(term.wait(number, SOON).status, Some(130));
    }

    #[test]
    fn a_proposal_is_typed_when_free_and_not_over_a_running_command() {
        let term = Term::asleep(None);
        term.propose("echo here");
        until(&term, |t| shows(t, "echo here"));
        term.run("sleep 60").unwrap();
        term.propose("echo not-now");
        std::thread::sleep(Duration::from_millis(300));
        assert!(!shows(&term, "not-now"));
    }

    #[test]
    fn a_shell_that_ends_while_asked_is_not_waited_for() {
        let term = Term::asleep(None);
        let closer = term.clone();
        let closing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            closer.close();
        });
        let started = Instant::now();
        assert!(term.integrate(false).is_err());
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        closing.join().unwrap();
    }

    #[test]
    fn each_number_gives_its_own_command() {
        let shells = marking_shells();
        assert!(!shells.is_empty(), "no shell to test with");
        for term in shells {
            until(&term, |t| shows(t, "$ "));
            term.integrate(false).unwrap();
            let one = term.run("echo one").unwrap();
            assert_eq!(term.wait(one, SOON).output, "one\n");
            let two = term.run("echo two").unwrap();
            assert_eq!(term.wait(two, SOON).output, "two\n");
            // A command that ended is given at once, not after the wait.
            let started = Instant::now();
            assert_eq!(term.wait(one, SOON).output, "one\n");
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "{:?}",
                started.elapsed()
            );
            assert!(
                !shows(&term, "eval 'echo"),
                "a single line is typed as it is"
            );
        }
    }

    #[test]
    fn nothing_is_typed_into_a_question() {
        for question in [
            "me@box's password: ",
            "[sudo] password for me: ",
            "Enter passphrase for key '/k': ",
            &format!("Enter passphrase for key '/{}': ", "k".repeat(200)),
            "continue connecting (yes/no/[fingerprint])? ",
        ] {
            let term = told(&["hello\r\n", question]);
            let refused = term.run("ls").unwrap_err();
            assert!(refused.contains("answer from the user"), "{question}");
            assert_eq!(term.integrate(false).unwrap_err(), refused);
        }
        for prompt in ["$ ", "passphrase $ ", "name: "] {
            assert!(told(&[prompt]).run("ls").is_ok(), "{prompt}");
        }
        let term = told(&["$ "]);
        term.shared.lock().setup = Setup::Asked;
        assert!(term.run("ls").unwrap_err().contains("set up"));
    }

    /// The shells here that can mark their commands.
    fn marking_shells() -> Vec<Arc<Term>> {
        // One closure starts them all, so the gate does not ask for a bash
        // that a machine may not have.
        const BASH: &[&str] = &["--norc", "--noprofile", "-i"];
        let shells = [
            ("/opt/homebrew/bin/bash", BASH),
            ("/usr/local/bin/bash", BASH),
            ("/usr/bin/bash", BASH),
            ("/bin/zsh", &["-f", "-i"]),
        ];
        let marks = |p: &str| {
            let mut asked = Command::new(p);
            asked.args(["-c", "((BASH_VERSINFO[0] >= 5))"]);
            p.ends_with("zsh") && Path::new(p).is_file()
                || matches!(asked.status(), Ok(s) if s.success())
        };
        shells
            .into_iter()
            .filter(|(p, _)| marks(p))
            .map(|(p, args)| program(p, args))
            .collect()
    }

    #[test]
    fn a_shell_can_mark_every_command() {
        // The loop below needs no other process, which a loaded Mac may fail
        // to put in the foreground.
        let shells = marking_shells();
        assert!(!shells.is_empty(), "no shell to test with");
        for term in shells {
            // Asked at its prompt, as a user would.
            until(&term, |t| shows(t, "$ "));
            term.integrate(false).unwrap();
            assert!(term.integrated());
            // One the user typed.
            term.send(b"cd / && printf 'no newline'\r");
            until(&term, |t| t.reports().len() == 1);
            let first = &term.reports()[0];
            assert_eq!(first.command, "cd / && printf 'no newline'");
            assert_eq!(
                (first.output.as_str(), first.status),
                ("no newline", Some(0))
            );
            assert_eq!(term.folder(), "/");
            // One the app typed shows as it is, and says how it ended.
            let report = ran(&term, "ls /no/such; (exit 3)");
            assert_eq!(report.status, Some(3));
            assert!(report.output.contains("/no/such"), "{report:?}");
            assert!(!shows(&term, "777"), "nothing of ours on the screen");
            assert_eq!(ran(&term, "echo a\necho b").output, "a\nb\n");
            // One the shell cannot read ends too.
            let broken = ran(&term, "echo )");
            assert!(broken.status != Some(0) && !broken.output.is_empty());
            // Ctrl-C is reported by the shell.
            let number = term.run("echo begun; while :; do :; done").unwrap();
            until(&term, |t| {
                t.wait(number, Duration::ZERO).output == "begun\n"
            });
            assert_eq!(
                term.running().as_deref(),
                Some("echo begun; while :; do :; done")
            );
            term.send(&[3]);
            // bash says 0 after a stopped loop, zsh 130.
            assert!(term.wait(number, SOON).status.is_some());
            // Asked again, it still marks each command once.
            term.integrate(true).unwrap();
            let count = term.reports().len();
            assert_eq!(ran(&term, "echo once").output, "once\n");
            assert_eq!(term.reports().len(), count + 1);
            // A proposed command waits for Enter.
            term.propose("echo from\nproposed");
            until(&term, |t| shows(t, "echo from proposed"));
            assert!(term.running().is_none());
            term.send(b"\r");
            until(&term, |t| t.reports().len() == count + 2);
            assert_eq!(term.reports()[count + 1].output, "from proposed\n");
            term.run("sleep 30").unwrap();
            term.propose("echo not-now");
            assert!(!shows(&term, "not-now"));
        }
    }

    #[test]
    fn a_shell_that_cannot_mark_says_so() {
        let term = program("/bin/sh", &["-c", "sleep 0.3"]);
        let error = term.integrate(false).unwrap_err();
        assert!(error.contains("no answer"), "{error}");
        // The script is taken by something that is no such shell.
        let fake = "read -r l; printf '\\033]777;s3;ready\\007'; read -r l; \
                    printf '\\033]777;s3;refused\\007'; sleep 30";
        let term = program("/bin/sh", &["-c", fake]);
        let error = term.integrate(false).unwrap_err();
        assert!(error.contains("bash 4.4"), "{error}");
        assert!(!term.integrated());
    }

    #[test]
    fn a_process_aside_uses_the_terminals_connection() {
        let words = |c: &Command| -> Vec<String> {
            let args = c.get_args().map(|a| a.to_string_lossy().into_owned());
            args.collect()
        };
        let here = plain_shell(&["-i"]);
        let out = here.aside("echo $((1+1))").output().unwrap();
        assert_eq!(out.stdout, b"2\n");
        let there = Term::ssh("me@lmkit-test.invalid:22").unwrap();
        let socket = there.socket.clone().unwrap();
        let folder = socket.parent().unwrap().to_path_buf();
        assert!(folder.is_dir());
        let args = words(&there.aside("ls 'a'"));
        assert!(args.contains(&format!("-oControlPath={}", socket.display())));
        assert_eq!(
            args[args.len() - 5..],
            [
                "-p",
                "22",
                "--",
                "me@lmkit-test.invalid",
                r"exec sh -c 'ls '\''a'\'''"
            ]
        );
        there.close();
        assert!(!folder.exists(), "nothing is left behind");
    }

    #[test]
    fn commands_share_one_shell_and_report_how_they_ended() {
        let term = plain_shell(&["-i"]);
        assert!(term.running().is_none() && term.reports().is_empty());
        let report = ran(&term, "printf 'a\\nb\\n'");
        assert_eq!((report.output.as_str(), report.status), ("a\nb\n", Some(0)));
        assert_eq!(term.reports(), [report]);
        // The folder and variables carry over.
        ran(&term, "cd / && NAME=\"it's\"");
        assert_eq!(ran(&term, "echo $NAME $PWD").output, "it's /\n");
        assert_eq!(ran(&term, "false").status, Some(1));
        // It is a terminal: programs see one.
        assert_eq!(
            ran(&term, "test -t 0 && test -t 1 && echo tty").output,
            "tty\n"
        );

        // One at a time, and Ctrl-C ends the wait.
        let number = term.run("echo begun; while :; do :; done").unwrap();
        assert_eq!(term.run("echo").unwrap_err(), "a command is still running");
        until(&term, |t| {
            t.wait(number, Duration::ZERO).output == "begun\n"
        });
        let waiting = term.wait(number, Duration::from_millis(50));
        assert!(waiting.status.is_none() && waiting.command.ends_with("done"));
        term.send(&[3]);
        assert_eq!(term.wait(number, SOON).status, Some(130));

        // A full-screen program keeps the keys.
        term.send(b"printf '\\033[?1049h'\r");
        until(&term, |t| t.with_screen(vt100::Screen::alternate_screen));
        assert!(term.run("echo").unwrap_err().contains("full-screen"));
        term.send(b"printf '\\033[?1049l'\r");
        until(&term, |t| !t.with_screen(vt100::Screen::alternate_screen));

        term.close();
        assert!(term.closed() && term.running().is_none());
        assert_eq!(term.run("echo").unwrap_err(), "the terminal has ended");
    }

    #[test]
    fn typing_answers_prompts_and_the_screen_resizes_and_scrolls() {
        let term = plain_shell(&["-i"]);
        // What `sudo` or `ssh` would ask.
        term.send(b"printf 'Password: '; read -r secret; echo got-$secret\r");
        until(&term, |t| shows(t, "Password: "));
        term.send(b"hunter2\r");
        until(&term, |t| shows(t, "got-hunter2"));

        let before = term.version();
        term.resize(30, 100);
        assert_eq!(term.with_screen(size), (30, 100));
        assert!(term.version() > before);
        let before = term.version();
        term.resize(30, 100);
        assert_eq!(term.version(), before, "nothing to do");
        assert_eq!(ran(&term, "stty size").output, "30 100\n");

        term.resize(3, 100);
        ran(&term, "seq 1 50");
        assert!(!shows(&term, "1\n2\n"));
        term.scroll(500);
        assert!(term.with_screen(|s| s.scrollback()) > 0);
        term.scroll(-1);
        term.send(b"");
        assert_eq!(
            term.with_screen(|s| s.scrollback()),
            0,
            "typing looks at the end"
        );

        // Pasted lines arrive as lines.
        term.paste("echo pasted-one\necho pasted-two\n");
        until(&term, |t| shows(t, "pasted-two"));
        term.send(b"printf '\\033[?2004h'; cat -v\r");
        until(&term, |t| t.with_screen(vt100::Screen::bracketed_paste));
        term.paste("x\n");
        until(&term, |t| shows(t, "200~x"));
    }

    #[test]
    fn a_long_output_keeps_its_end_and_a_dead_shell_is_closed() {
        let term = plain_shell(&["-i"]);
        let report = ran(
            &term,
            "i=0; while [ $i -lt 30000 ]; do echo line-$i; i=$((i+1)); done",
        );
        assert!(report.output.len() <= CAPTURE && report.output.ends_with("line-29999\n"));
        term.run("exit 0").unwrap();
        until(&term, Term::closed);
        assert_eq!(term.reports().last().unwrap().status, Some(-1));
    }

    #[test]
    fn dropping_ends_the_shell() {
        let term = Term::local(std::env::temp_dir()).unwrap();
        let shared = term.shared.clone();
        drop(term);
        assert!(shared.lock().closed);
    }

    #[cfg(unix)]
    #[test]
    fn a_password_is_asked_for_typed_and_kept_out_of_the_report() {
        let term = plain_shell(&[]);
        assert_eq!(term.password_prompt(), None);
        // A program that echoes what it reads, the worst case.
        let number = term
            .run("printf '[sudo] password for me: '; read x; echo got $x")
            .unwrap();
        let limit = Duration::from_millis(300);
        let waiting = term.wait_for_user(number, limit);
        assert_eq!(waiting.status, None);
        // Linux's sh can leave its own "$ " in front.
        let asked = term.password_prompt().unwrap();
        assert!(asked.ends_with("[sudo] password for me:"));
        term.answer_password("hunter22");
        let report = term.wait_for_user(number, Duration::from_secs(10));
        assert!(report.output.contains("got ••••"), "{}", report.output);
        assert!(!report.output.contains("hunter22"), "{}", report.output);
        // An empty answer is only Enter.
        term.answer_password("");
    }

    #[cfg(unix)]
    #[test]
    fn only_a_password_prompt_makes_the_wait_longer() {
        let term = plain_shell(&[]);
        let number = term.run("read x").unwrap();
        let started = Instant::now();
        let report = term.wait_for_user(number, Duration::from_millis(400));
        assert_eq!(report.status, None);
        assert!(started.elapsed() < Duration::from_millis(1400));
        term.send(b"\n");
    }

    #[cfg(unix)]
    #[test]
    fn capture_turns_itself_on_once_the_login_is_through() {
        let pause = Duration::from_millis(300);
        // Either shell that can mark its commands: Linux runners have no zsh.
        let shells: [(&str, &[&str]); 2] = [
            ("/bin/zsh", &["-f", "-i"]),
            ("/usr/bin/bash", &["--norc", "--noprofile", "-i"]),
        ];
        let found = shells.into_iter().find(|s| Path::new(s.0).is_file());
        let (path, args) = found.expect("zsh or bash");
        let mut shell = CommandBuilder::new(path);
        shell.args(args);
        let term = Term::spawn(Some("box".into()), None, secret(), shell).unwrap();
        // No shared connection, so no login to see.
        assert!(!term.logged_in("ssh"));
        term.capture_once_ready(|_| false, Duration::from_millis(1));
        assert!(!term.integrated());
        term.capture_once_ready(|_| true, pause);
        assert!(term.integrated() && term.quiet());
        // Already on: nothing to do.
        let at = std::time::Instant::now();
        term.capture_once_ready(Term::quiet, pause);
        assert!(at.elapsed() < pause);
        term.close();
        assert!(!term.quiet());
        assert!(!plain_shell(&[]).logged_in("true"));
    }

    #[test]
    fn the_shared_connection_says_whether_the_login_is_through() {
        let term = |socket: Option<PathBuf>| {
            let mut sleep = CommandBuilder::new("/bin/sleep");
            sleep.arg("60");
            Term::spawn(Some("box".into()), socket, secret(), sleep).unwrap()
        };
        let folder = tempfile::tempdir().unwrap();
        let shared = term(Some(folder.path().join("mine").join("s")));
        assert!(shared.logged_in("true"));
        assert!(!shared.logged_in("false"));
        assert!(!term(None).logged_in("true"), "nothing to check");
        // A host is waited for on the side.
        let held = Arc::strong_count(&shared);
        shared.capture_after_login();
        assert!(Arc::strong_count(&shared) > held, "someone waits");
        let shut = plain_shell(&[]);
        shut.close();
        let at = std::time::Instant::now();
        shut.capture_once_ready(Term::quiet, Duration::from_secs(1));
        assert!(at.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_history_file_is_read_newest_first_and_each_command_once() {
        let file = "ls\n: 17:0;git status\n#1700000000\n\n  ls  \ncd /tmp\n";
        assert_eq!(history_of(file), ["cd /tmp", "ls", "git status"]);
        // The app's own setup is in the shell's history too.
        let file = format!("id\n{}\n{}\n", ask("s"), line("ls", "s"));
        assert_eq!(history_of(&file), ["id"]);
    }
}
