//! What the model may do besides talk. Every call that changes or reads
//! something on this computer, or opens an address the model chose, waits for
//! the user; only reading an enabled skill and searching run by themselves.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use lmkit_core::openai::ToolCall;
use serde_json::{Value, json};

use crate::skills::{self, Skill};
use crate::web;

/// The longest result handed back to the model.
const RESULT_CHARS: usize = 8000;
/// Read of a file at most.
const READ: u64 = 2_000_000;
const COMMAND_TIME: Duration = Duration::from_secs(60);

/// How much runs without asking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Approval {
    /// Every call that touches anything waits.
    #[default]
    Ask,
    /// Reading files and read-only MCP tools run by themselves.
    Reads,
    /// Everything runs, but terminal commands still wait.
    Auto,
    /// Dangerous: nothing waits, commands on the terminal's machine included.
    Full,
}

impl Approval {
    pub const EACH: [Approval; 4] = [
        Approval::Ask,
        Approval::Reads,
        Approval::Auto,
        Approval::Full,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Approval::Ask => "Ask",
            Approval::Reads => "Auto read",
            Approval::Auto => "Auto",
            Approval::Full => "Full auto",
        }
    }

    pub fn explain(self) -> &'static str {
        match self {
            Approval::Ask => "Every command, file and page waits for your OK.",
            Approval::Reads => {
                "Files of the working folder are read without asking. Hidden files, other \
                 folders, writing, commands and web pages still ask."
            }
            Approval::Auto => {
                "Everything runs without asking, including commands that delete or send data. \
                 Commands typed into the terminal still ask. Back to Ask when the app restarts."
            }
            Approval::Full => {
                "DANGEROUS: nothing asks, not even commands in your terminal or on your server. \
                 A web page or command output can trick the model into deleting or sending \
                 data. Back to Ask when the app restarts."
            }
        }
    }
}

/// The most rounds of tool calls one question may take.
pub const MAX_ROUNDS: usize = 10;

/// What the user has switched on; everything starts off.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Enabled {
    pub search: bool,
    /// Files and shell.
    pub shell: bool,
    /// Helpers the model may hand a task to.
    pub agents: bool,
    /// Skills, by name.
    pub skills: Vec<String>,
    /// MCP servers, by name.
    pub mcp: Vec<String>,
    /// A SearXNG server to search with instead of DuckDuckGo.
    pub searxng: String,
    pub approval: Approval,
}

const FILE: &str = "tools.json";

impl Enabled {
    pub fn load(state_dir: &Path) -> Self {
        let mut enabled: Self = std::fs::read_to_string(state_dir.join(FILE))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        // Running everything unasked is chosen afresh each time.
        if matches!(enabled.approval, Approval::Auto | Approval::Full) {
            enabled.approval = Approval::Ask;
        }
        enabled
    }

    pub fn save(&self, state_dir: &Path) -> Result<(), String> {
        // Printing a `Value` cannot fail, unlike serializing to a `String`.
        let text = format!("{:#}", serde_json::json!(self));
        std::fs::write(state_dir.join(FILE), text).map_err(|e| e.to_string())
    }

    /// Switch `name` of a list on or off.
    pub fn flip(list: &mut Vec<String>, name: &str) {
        match list.iter().position(|n| n == name) {
            Some(at) => {
                list.remove(at);
            }
            None => list.push(name.to_string()),
        }
    }
}

/// Said with the command tools: a small model otherwise answers that it has
/// no access to the computer. `host` is where the open terminal is, when that
/// is another machine.
pub fn how_to(offered: &[Value], host: Option<&str>) -> Option<String> {
    offered
        .iter()
        .any(|t| {
            matches!(
                t["function"]["name"].as_str(),
                Some("run_command" | "terminal_run")
            )
        })
        .then(|| {
            let how = "When a task needs a program or information from the computer, call the \
                       tool at once: do not ask the user for the command or the path. Find out \
                       yourself with `which`, `--help` and `ls`. The app asks the user before \
                       anything runs.";
            let here = std::env::consts::OS;
            // The other machine comes first: told about this one first, a small
            // model answers that it cannot reach the server.
            match host {
                None => {
                    format!("You can run commands on this {here} computer with your tools. {how}")
                }
                Some(host) => format!(
                    "The user has a terminal open on {host}, and you control it with the \
                     terminal_run tool: it runs commands there, over the SSH session that is \
                     already connected. Use it for every task, unless the user asks about this \
                     {here} computer. {how}"
                ),
            }
        })
}

/// One function definition in the shape the chat request takes.
pub fn definition(name: &str, description: &str, parameters: Value) -> Value {
    json!({
        "type": "function",
        "function": {"name": name, "description": description, "parameters": parameters},
    })
}

/// A schema of required string parameters.
fn strings(names: &[(&str, &str)]) -> Value {
    let properties: serde_json::Map<String, Value> = names
        .iter()
        .map(|(name, what)| {
            (
                name.to_string(),
                json!({"type": "string", "description": what}),
            )
        })
        .collect();
    let required: Vec<&str> = names.iter().map(|(name, _)| *name).collect();
    json!({"type": "object", "properties": properties, "required": required})
}

/// The built-in tools `enabled` offers.
pub fn builtin(enabled: &Enabled) -> Vec<Value> {
    let mut tools = Vec::new();
    if enabled.search {
        tools.push(definition(
            "web_search",
            "Search the web. Returns titles, addresses and snippets.",
            strings(&[("query", "What to search for")]),
        ));
        tools.push(definition(
            "web_fetch",
            "Read the text of one web page.",
            strings(&[("url", "An http or https address")]),
        ));
    }
    if enabled.shell {
        tools.push(definition(
            "run_command",
            "Run a shell command in the working folder and return its output.",
            strings(&[("command", "The command line")]),
        ));
        tools.push(definition(
            "read_file",
            "Read a text file.",
            strings(&[("path", "Path, absolute or from the working folder")]),
        ));
        tools.push(definition(
            "write_file",
            "Create or replace a text file.",
            strings(&[
                ("path", "Path, absolute or from the working folder"),
                ("content", "The whole new content"),
            ]),
        ));
    }
    if enabled.agents {
        tools.push(definition(
            crate::agent::TOOL,
            "Hand a self-contained task to a helper with a fresh, empty memory. Use it \
             for work that reads or runs a lot (searching files, several commands) so \
             this conversation stays short. Describe the task completely: it sees \
             nothing else. It returns a short answer.",
            strings(&[("task", "The whole task, with every detail the helper needs")]),
        ));
    }
    if !enabled.skills.is_empty() {
        tools.push(definition(
            "load_skill",
            "Read the instructions of one of your skills.",
            strings(&[("name", "The skill's name")]),
        ));
    }
    tools
}

/// Whether `call` may run without asking the user. `read_only` is what an
/// MCP server says about its own tool, or [`Context::plain_read`].
pub fn runs_unasked(call: &ToolCall, enabled: &Enabled, read_only: bool) -> bool {
    match call.name.as_str() {
        "load_skill" => !enabled.skills.is_empty(),
        // What the helper itself runs is asked about by the same rules.
        crate::agent::TOOL => enabled.agents,
        "web_search" => enabled.search,
        // A shell on a real machine: only the dangerous level lets it run
        // unasked, else "Always allow" for that exact command there.
        "terminal_run" => enabled.approval == Approval::Full,
        _ => match enabled.approval {
            Approval::Ask => false,
            Approval::Reads => read_only,
            Approval::Auto | Approval::Full => true,
        },
    }
}

/// What the tools work with.
#[derive(Clone, Debug)]
pub struct Context {
    pub home: PathBuf,
    /// Where commands run and relative paths start: the project, else home.
    pub folder: PathBuf,
    pub enabled: Enabled,
    /// Where a helper asks; none inside a helper.
    pub agent: Option<crate::agent::Config>,
}

impl Context {
    fn path(&self, text: &str) -> PathBuf {
        match text.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            // Joining an absolute path gives that path.
            None => self.folder.join(text),
        }
    }

    /// Whether `call` reads an ordinary file of the working folder. Elsewhere,
    /// and in hidden files, are keys and passwords: a page the model has read
    /// could have it fetch one and pass it on in a search.
    pub fn plain_read(&self, call: &ToolCall) -> bool {
        let args: Value = serde_json::from_str(&call.arguments).unwrap_or_default();
        let real = |path: &Path| std::fs::canonicalize(path).ok();
        let file = args["path"].as_str().and_then(|p| real(&self.path(p)));
        let inside = file.zip(real(&self.folder)).and_then(|(file, folder)| {
            let inside = file.strip_prefix(folder).ok()?;
            Some(inside.to_path_buf())
        });
        let hidden = |path: PathBuf| {
            path.iter()
                .any(|part| part.to_string_lossy().starts_with('.'))
        };
        call.name == "read_file" && inside.is_some_and(|path| !hidden(path))
    }

    /// Run a built-in tool. The error text is for the model as much as the
    /// result is.
    pub fn run(&self, call: &ToolCall) -> Result<String, String> {
        let args: Value = serde_json::from_str(&call.arguments)
            .map_err(|e| format!("the arguments are not JSON: {e}"))?;
        let arg = |name: &str| {
            args[name]
                .as_str()
                .ok_or_else(|| format!("missing \"{name}\""))
        };
        // A tool that was switched off does not run, whatever was asked.
        let on = builtin(&self.enabled)
            .iter()
            .any(|t| t["function"]["name"] == call.name.as_str());
        if !on {
            return Err(format!("{} is not switched on", call.name));
        }
        let result = match call.name.as_str() {
            "web_search" => web::search(&self.enabled.searxng, arg("query")?)?,
            "web_fetch" => web::fetch(arg("url")?)?,
            "run_command" => shell(&self.folder, arg("command")?, COMMAND_TIME)?,
            "read_file" => {
                let file = std::fs::File::open(self.path(arg("path")?)).map_err(said)?;
                let mut bytes = Vec::new();
                // More would be clipped anyway, and a device never ends.
                std::io::Read::read_to_end(&mut std::io::Read::take(file, READ), &mut bytes)
                    .map_err(said)?;
                if bytes.contains(&0) {
                    return Err("this is not a text file".into());
                }
                String::from_utf8_lossy(&bytes).into_owned()
            }
            "write_file" => {
                let path = self.path(arg("path")?);
                let content = arg("content")?;
                std::fs::write(&path, content).map_err(said)?;
                format!("Wrote {} bytes to {}", content.len(), path.display())
            }
            crate::agent::TOOL => {
                let config = self.agent.as_ref().ok_or("no model to ask")?;
                crate::agent::run(config, self, arg("task")?)?
            }
            _ => self.skill(arg("name")?)?,
        };
        Ok(clip(&result))
    }

    fn skill(&self, name: &str) -> Result<String, String> {
        let found: Vec<Skill> = skills::find_in(&self.home, &self.folder);
        let skill = found
            .iter()
            .find(|s| s.name == name && self.enabled.skills.contains(&s.name))
            .ok_or_else(|| format!("no skill called {name}"))?;
        skill.text().map_err(said)
    }
}

/// Keep the start and the end of a long result: errors tend to be last.
pub fn clip(text: &str) -> String {
    let count = text.chars().count();
    if count <= RESULT_CHARS {
        return text.to_string();
    }
    let half = RESULT_CHARS / 2;
    let head: String = text.chars().take(half).collect();
    let tail: String = text.chars().skip(count - half).collect();
    format!(
        "{head}\n… {} characters left out …\n{tail}",
        count - 2 * half
    )
}

/// The `PATH` of a login shell: an app opened from the Dock starts with a
/// bare one, and `npx`, `uvx` and the user's own commands live elsewhere.
pub fn login_path() -> &'static str {
    static PATH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        let own = std::env::var("PATH").unwrap_or_default();
        let shell = std::env::var("SHELL").unwrap_or("/bin/sh".into());
        // Windows has no login shell to ask: it answers nothing there.
        asked_path(&shell).unwrap_or(own)
    })
}

fn asked_path(shell: &str) -> Option<String> {
    let out = Command::new(shell)
        .args(["-lc", "printf %s \"$PATH\""])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    // A profile may print things of its own first.
    let text = String::from_utf8_lossy(&out.stdout);
    let path = text.lines().last()?.trim();
    path.contains('/').then(|| path.to_string())
}

pub(crate) fn said(error: std::io::Error) -> String {
    error.to_string()
}

fn shell_program(windows: bool) -> (&'static str, &'static str) {
    if windows { ("cmd", "/C") } else { ("sh", "-c") }
}

/// Run a command line, giving up (and killing it) after `limit`.
pub fn shell(dir: &Path, line: &str, limit: Duration) -> Result<String, String> {
    // One file for both streams keeps their order and cannot fill up a pipe.
    let out = std::env::temp_dir().join(format!("lmkit-tool-{}", crate::term::secret()));
    // New, and only the user's: other people may share the temporary folder.
    let mut new = std::fs::File::options();
    new.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut new, 0o600);
    let file = new.open(&out).map_err(said)?;
    let errors = file.try_clone().map_err(said)?;
    let (program, flag) = shell_program(cfg!(windows));
    let mut command = Command::new(program);
    command.args([flag, line]);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command
        .env("PATH", login_path())
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(file)
        .stderr(errors)
        .spawn()
        .map_err(|e| e.to_string())?;
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(said)? {
            break Some(status);
        }
        if started.elapsed() >= limit {
            // The group takes the command's own children with it.
            #[cfg(unix)]
            let _ = Command::new("kill")
                .args(["-KILL", &format!("-{}", child.id())])
                .status();
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let text = String::from_utf8_lossy(&std::fs::read(&out).unwrap_or_default()).into_owned();
    let _ = std::fs::remove_file(&out);
    Ok(match status {
        Some(status) if status.success() => text,
        Some(status) => format!("{text}\n[{status}]"),
        None => format!("{text}\n[stopped after {} s]", limit.as_secs()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, arguments: Value) -> ToolCall {
        ToolCall {
            id: "1".into(),
            name: name.into(),
            arguments: arguments.to_string(),
        }
    }

    fn all(home: &Path) -> Context {
        Context {
            home: home.to_path_buf(),
            folder: home.to_path_buf(),
            enabled: Enabled {
                search: true,
                shell: true,
                skills: vec!["s".into()],
                ..Default::default()
            },
            agent: None,
        }
    }

    #[test]
    fn a_remote_terminal_is_named_in_the_instruction() {
        let offered = [definition("terminal_run", "", json!({}))];
        let here = how_to(&offered, None).unwrap();
        assert!(here.starts_with("You can run commands on this"));
        let there = how_to(&offered, Some("me@box")).unwrap();
        assert!(there.starts_with("The user has a terminal open on me@box,"));
        assert!(how_to(&[], Some("me@box")).is_none());
    }

    #[test]
    fn what_is_switched_on_is_offered_saved_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let mut enabled = Enabled::load(dir.path());
        assert!(builtin(&enabled).is_empty());
        enabled.shell = true;
        Enabled::flip(&mut enabled.skills, "a");
        Enabled::flip(&mut enabled.skills, "b");
        Enabled::flip(&mut enabled.skills, "a");
        enabled.save(dir.path()).unwrap();
        assert_eq!(Enabled::load(dir.path()), enabled);
        assert_eq!(enabled.skills, ["b"]);
        // Each tool says what it needs.
        let run = &builtin(&enabled)[0]["function"]["parameters"];
        assert_eq!(run["required"], json!(["command"]));
        assert_eq!(run["properties"]["command"]["type"], "string");
        let names: Vec<String> = builtin(&enabled)
            .iter()
            .map(|t| t["function"]["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            ["run_command", "read_file", "write_file", "load_skill"]
        );
        assert!(enabled.save(&dir.path().join("none")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_device_is_no_text_and_does_not_hang() {
        let home = tempfile::tempdir().unwrap();
        let read = |path: &str| all(home.path()).run(&call("read_file", json!({"path": path})));
        assert!(read("/dev/zero").unwrap_err().contains("not a text file"));
        assert!(read(".").is_err(), "a folder");
    }

    #[test]
    fn only_ordinary_files_of_the_folder_are_plain_reads() {
        let home = tempfile::tempdir().unwrap();
        let project = home.path().join("project");
        std::fs::create_dir_all(project.join(".git")).unwrap();
        for file in ["key", "project/a.txt", "project/.env", "project/.git/x"] {
            std::fs::write(home.path().join(file), "").unwrap();
        }
        let context = Context {
            folder: project.clone(),
            ..all(home.path())
        };
        let plain = |path: &str| context.plain_read(&call("read_file", json!({"path": path})));
        assert!(plain("a.txt") && plain("~/project/a.txt"));
        for asked in ["../key", "~/key", ".env", ".git/x", "none", "/etc/hosts"] {
            assert!(!plain(asked), "{asked}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(home.path().join("key"), project.join("link")).unwrap();
            assert!(!plain("link"), "a link leads out");
        }
        assert!(!context.plain_read(&call("write_file", json!({"path": "a.txt"}))));
        assert!(!context.plain_read(&call("read_file", json!({}))));
    }

    #[test]
    fn only_reading_skills_and_searching_run_unasked() {
        let dir = tempfile::tempdir().unwrap();
        let on = all(dir.path()).enabled;
        for (name, unasked) in [
            ("load_skill", true),
            ("web_search", true),
            ("web_fetch", false),
            ("run_command", false),
            ("read_file", false),
            ("write_file", false),
            ("anything_else", false),
        ] {
            let call = call(name, json!({}));
            assert_eq!(runs_unasked(&call, &on, false), unasked, "{name}");
        }
        let off = Enabled::default();
        assert!(!runs_unasked(&call("load_skill", json!({})), &off, false));
        assert!(!runs_unasked(&call("web_search", json!({})), &off, false));
        let level = |approval| Enabled {
            approval,
            ..on.clone()
        };
        let runs = |name: &str, approval, read_only| {
            runs_unasked(&call(name, json!({})), &level(approval), read_only)
        };
        assert!(!runs("read_file", Approval::Reads, false));
        assert!(runs("read_file", Approval::Reads, true));
        assert!(runs("mcp_tool", Approval::Reads, true));
        assert!(!runs("mcp_tool", Approval::Ask, true));
        assert!(!runs("web_fetch", Approval::Reads, false));
        assert!(!runs("run_command", Approval::Reads, false));
        assert!(runs("run_command", Approval::Auto, false));
        assert!(runs("run_command", Approval::Full, false));
        assert!(!runs("terminal_run", Approval::Auto, true));
        assert!(runs("terminal_run", Approval::Full, false));
        assert_eq!(
            Approval::EACH.map(Approval::label),
            ["Ask", "Auto read", "Auto", "Full auto"]
        );
        assert!(Approval::EACH.iter().all(|a| !a.explain().is_empty()));
    }

    #[test]
    fn auto_does_not_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        for (saved, loaded) in [
            (Approval::Auto, Approval::Ask),
            (Approval::Full, Approval::Ask),
            (Approval::Reads, Approval::Reads),
        ] {
            let enabled = Enabled {
                approval: saved,
                ..Default::default()
            };
            enabled.save(dir.path()).unwrap();
            assert_eq!(Enabled::load(dir.path()).approval, loaded);
        }
    }

    #[cfg(unix)]
    #[test]
    fn files_and_commands_work_from_home() {
        let dir = tempfile::tempdir().unwrap();
        let tools = all(dir.path());
        let wrote = tools
            .run(&call(
                "write_file",
                json!({"path": "~/a.txt", "content": "hi"}),
            ))
            .unwrap();
        assert!(wrote.starts_with("Wrote 2 bytes"), "{wrote}");
        assert_eq!(
            tools
                .run(&call("read_file", json!({"path": "a.txt"})))
                .unwrap(),
            "hi"
        );
        let ran = |line: &str| {
            tools
                .run(&call("run_command", json!({"command": line})))
                .unwrap()
        };
        assert_eq!(ran("cat a.txt"), "hi");
        assert!(ran("echo no >&2; exit 3").contains("no\n\n[exit status: 3]"));
        let slow = shell(
            dir.path(),
            "echo early; sleep 30",
            Duration::from_millis(200),
        )
        .unwrap();
        assert!(
            slow.contains("early") && slow.contains("[stopped after"),
            "{slow}"
        );
        let fail = |name: &str, args: Value| tools.run(&call(name, args)).unwrap_err();
        assert!(fail("read_file", json!({"path": "none"})).contains("No such"));
        assert!(fail("read_file", json!({})).contains("missing \"path\""));
        assert!(!fail("write_file", json!({"path": "/no/such/x", "content": ""})).is_empty());
        assert!(fail("web_fetch", json!({"url": "ftp://x"})).contains("only http"));
        let mut broken = call("read_file", json!({}));
        broken.arguments = "{".into();
        assert!(tools.run(&broken).unwrap_err().contains("not JSON"));
        // Switched off means off, even if the model asks.
        let none = Context {
            home: dir.path().into(),
            folder: dir.path().into(),
            enabled: Enabled::default(),
            agent: None,
        };
        let refused = none.run(&call("run_command", json!({"command": "true"})));
        assert!(refused.unwrap_err().contains("not switched on"));
    }

    #[test]
    fn a_skill_is_read_only_when_enabled() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["s", "other"] {
            let folder = dir.path().join(".claude/skills").join(name);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("SKILL.md"), format!("do {name}")).unwrap();
        }
        let tools = all(dir.path());
        let load = |name: &str| tools.run(&call("load_skill", json!({"name": name})));
        assert_eq!(load("s").unwrap(), "do s");
        assert!(load("other").unwrap_err().contains("no skill"));
    }

    #[cfg(unix)]
    #[test]
    fn the_login_shell_says_where_commands_are() {
        assert!(login_path().contains('/'));
        assert!(asked_path("/bin/sh").is_some());
        assert_eq!(asked_path("/no/such/shell"), None);
        assert_eq!(asked_path("false"), None);
    }

    #[test]
    fn long_results_keep_both_ends() {
        let text = format!("start{}end", "x".repeat(20_000));
        let short = clip(&text);
        assert!(short.starts_with("start") && short.ends_with("end"));
        assert!(short.contains("characters left out") && short.len() < 8100);
        assert_eq!(clip("small"), "small");
    }

    #[test]
    fn saving_and_starting_report_what_went_wrong() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(Enabled::default().save(file.path()).is_err());
        assert!(shell(&file.path().join("no"), "true", COMMAND_TIME).is_err());
    }

    #[test]
    fn a_search_goes_to_the_chosen_server() {
        let home = tempfile::tempdir().unwrap();
        let mut context = all(home.path());
        context.enabled.searxng = "http://127.0.0.1:1".into();
        assert!(
            context
                .run(&call("web_search", json!({"query": "q"})))
                .is_err()
        );
    }

    #[test]
    fn each_system_has_its_shell() {
        assert_eq!(shell_program(true), ("cmd", "/C"));
        assert_eq!(shell_program(false), ("sh", "-c"));
    }

    #[test]
    fn each_level_explains_itself_and_only_what_is_on_runs() {
        for level in Approval::EACH {
            assert!(level.explain().contains(' '), "{level:?}");
        }
        let context = Context {
            home: std::env::temp_dir(),
            folder: std::env::temp_dir(),
            enabled: Enabled {
                search: true,
                ..Default::default()
            },
            agent: None,
        };
        let call = |name: &str| {
            context.run(&ToolCall {
                id: "a".into(),
                name: name.into(),
                arguments: "{}".into(),
            })
        };
        assert_eq!(
            call("run_command"),
            Err("run_command is not switched on".into())
        );
        assert_eq!(call("web_search"), Err("missing \"query\"".into()));
    }
}
