//! A small Model Context Protocol client (stdio and streamable HTTP). The app
//! uses only the servers in `~/.lmkit/mcp.json`; those of Claude, opencode,
//! Copilot, VS Code and Cursor are copied there when the user asks. Nothing is
//! started until the user switches a server on.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::tools;

/// Long enough for `npx` to fetch a server the first time.
const WAIT: Duration = Duration::from_secs(90);
const VERSION: &str = "2025-06-18";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transport {
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
    Http {
        url: String,
        headers: BTreeMap<String, String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub name: String,
    /// The app whose settings named it.
    pub from: &'static str,
    pub transport: Transport,
}

impl Server {
    /// What switching it on will run or call, with secrets blanked for show.
    pub fn target(&self) -> String {
        match &self.transport {
            Transport::Stdio { command, args, .. } => {
                let mut shown = command.clone();
                let mut hide = false;
                for arg in args {
                    shown.push(' ');
                    let flag = arg.split('=').next().unwrap_or_default();
                    let secret = ["key", "token", "secret", "password", "auth"]
                        .iter()
                        .any(|w| flag.to_ascii_lowercase().contains(w));
                    if hide {
                        shown.push_str("•••");
                        hide = false;
                    } else if secret && flag.len() < arg.len() {
                        shown.push_str(&format!("{flag}=•••"));
                    } else {
                        hide = secret && arg.starts_with('-');
                        shown.push_str(arg);
                    }
                }
                shown
            }
            Transport::Http { url, .. } => {
                let plain = url.split(['?', '#']).next().unwrap_or_default();
                match plain.split_once("://") {
                    Some((scheme, rest)) => {
                        let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
                        let host = host.rsplit('@').next().unwrap_or_default();
                        format!("{scheme}://{host}{path}")
                    }
                    None => plain.to_string(),
                }
            }
        }
    }

    /// The mark of the service behind it.
    pub fn icon(&self) -> &'static str {
        icon_of(&format!("{} {}", self.name, self.target()))
    }
}

/// The first service named in `text`, most specific first.
pub fn icon_of(text: &str) -> &'static str {
    let text = text.to_ascii_lowercase();
    let words: Vec<&str> = text.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    let joined = words.concat();
    let has = |key: &str| {
        words
            .iter()
            .any(|w| *w == key || (key.len() > 4 && w.contains(key)))
    };
    [
        ("googlechat", "googlechat"),
        ("chatgoogleapis", "googlechat"),
        ("gcloud", "googlecloud"),
        ("googlecloud", "googlecloud"),
        ("gitlab", "gitlab"),
        ("github", "github"),
        ("git", "git"),
        ("intellij", "intellijidea"),
        ("idea", "intellijidea"),
        ("jetbrains", "jetbrains"),
        ("huggingface", "huggingface"),
        ("playwright", "playwright"),
        ("figma", "figma"),
        ("notion", "notion"),
        ("slack", "slack"),
        ("docker", "docker"),
        ("postgres", "postgresql"),
        ("linear", "linear"),
        ("sentry", "sentry"),
        ("datadog", "datadog"),
        ("cursor", "cursor"),
        ("vscode", "visualstudiocode"),
        ("claude", "claude"),
        ("anthropic", "anthropic"),
    ]
    .into_iter()
    .find(|(key, _)| match *key {
        // Names written in several words: `google-chat`, `hugging face`.
        "googlechat" | "chatgoogleapis" | "googlecloud" | "huggingface" => joined.contains(key),
        key => has(key),
    })
    .map_or("modelcontextprotocol", |(_, icon)| icon)
}

/// Where an operating system keeps application settings, under home.
fn support_dir(os: &str) -> &'static str {
    match os {
        "macos" => "Library/Application Support",
        "windows" => "AppData/Roaming",
        _ => ".config",
    }
}

fn gone(e: std::io::Error) -> String {
    format!("the server went away: {e}")
}

fn refused(e: ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(401 | 403) => {
            "the server needs a sign-in the app cannot do yet".to_string()
        }
        e => e.to_string(),
    }
}

fn silent(e: mpsc::RecvTimeoutError) -> String {
    match e {
        mpsc::RecvTimeoutError::Timeout => "the server did not answer".to_string(),
        mpsc::RecvTimeoutError::Disconnected => "the server stopped before answering".to_string(),
    }
}

/// The settings files looked at, under `home`, with the key that holds the
/// servers. The first server of a name wins.
fn sources(home: &Path) -> Vec<(&'static str, PathBuf, &'static str)> {
    let support = support_dir(std::env::consts::OS);
    let at = |path: &str| home.join(path);
    vec![
        ("LMKit", at(".lmkit/mcp.json"), "mcpServers"),
        ("Claude Code", at(".claude.json"), "mcpServers"),
        (
            "Claude Desktop",
            at(support).join("Claude/claude_desktop_config.json"),
            "mcpServers",
        ),
        ("opencode", at(".config/opencode/opencode.json"), "mcp"),
        ("opencode", at(".config/opencode/opencode.jsonc"), "mcp"),
        ("Copilot", at(".copilot/mcp-config.json"), "mcpServers"),
        ("VS Code", at(support).join("Code/User/mcp.json"), "servers"),
        ("Cursor", at(".cursor/mcp.json"), "mcpServers"),
    ]
}

/// JSON with `//` and `/* */` comments and trailing commas, as VS Code and
/// opencode write it.
fn strip_jsonc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        if quoted {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => quoted = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('/', Some('/')) => while chars.next_if(|c| *c != '\n').is_some() {},
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            ('}' | ']', _) => {
                // Drop a comma left before the closing bracket.
                let kept = out.trim_end().len();
                if out[..kept].ends_with(',') {
                    out.remove(kept - 1);
                }
                out.push(c);
            }
            _ => {
                quoted = c == '"';
                out.push(c);
            }
        }
    }
    out
}

/// `${NAME}` and `${env:NAME}` replaced from the environment.
fn expand(text: &str, var: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        let Some(end) = rest[at..].find('}') else {
            break;
        };
        let name = &rest[at + 2..at + end];
        let name = name.strip_prefix("env:").unwrap_or(name);
        out.push_str(&rest[..at]);
        match var(name) {
            Some(value) => out.push_str(&value),
            // Left as written, so the failure names it.
            None => out.push_str(&rest[at..=at + end]),
        }
        rest = &rest[at + end + 1..];
    }
    out.push_str(rest);
    out
}

fn transport(entry: &Value) -> Option<Transport> {
    let var = |name: &str| std::env::var(name).ok();
    let text = |v: &Value| v.as_str().map(|s| expand(s, &var));
    let map = |key: &str| -> BTreeMap<String, String> {
        entry[key]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), text(v)?)))
            .collect()
    };
    if let Some(url) = text(&entry["url"]) {
        return Some(Transport::Http {
            url,
            headers: map("headers"),
        });
    }
    // opencode gives the command and its arguments as one list.
    let (command, args) = match &entry["command"] {
        Value::Array(parts) => {
            let mut parts = parts.iter().filter_map(text);
            (parts.next()?, parts.collect())
        }
        command => (
            text(command)?,
            entry["args"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(text)
                .collect(),
        ),
    };
    let mut env = map("env");
    env.extend(map("environment"));
    Some(Transport::Stdio { command, args, env })
}

/// The servers one settings file names, as written.
fn entries(path: &Path, key: &str) -> serde_json::Map<String, Value> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Default::default();
    };
    let mut file: Value = serde_json::from_str(&strip_jsonc(&text)).unwrap_or_default();
    match file[key].take() {
        Value::Object(map) => map,
        _ => Default::default(),
    }
}

/// The servers of these settings files, by name.
fn read(files: &[(&'static str, PathBuf, &'static str)]) -> Vec<Server> {
    let mut found: Vec<Server> = Vec::new();
    for (from, path, key) in files {
        for (name, entry) in entries(path, key) {
            if found.iter().any(|s| s.name == name) {
                continue;
            }
            if let Some(transport) = transport(&entry) {
                found.push(Server {
                    name,
                    from,
                    transport,
                });
            }
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// The servers added to this app.
pub fn installed(home: &Path) -> Vec<Server> {
    read(&sources(home)[..1])
}

/// The servers other apps have that this one does not.
pub fn importable(home: &Path) -> Vec<Server> {
    let have = entries(&sources(home)[0].1, "mcpServers");
    let mut found = read(&sources(home)[1..]);
    found.retain(|s| !have.contains_key(&s.name));
    found
}

/// Rewrite `~/.lmkit/mcp.json`, private to the user. A file that does not
/// parse is left alone.
// shortcut: comments in that file are not kept; edit it by hand to keep them.
fn change(
    home: &Path,
    edit: impl FnOnce(&mut serde_json::Map<String, Value>) -> Result<(), String>,
) -> Result<(), String> {
    let path = home.join(".lmkit/mcp.json");
    let mut file = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<Value>(&strip_jsonc(&text))
            .map_err(|e| format!("{} is not valid JSON: {e}", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(crate::tools::said(e)),
    };
    let servers = file
        .as_object_mut()
        .map(|o| o.entry("mcpServers").or_insert_with(|| json!({})))
        .and_then(Value::as_object_mut)
        .ok_or_else(|| format!("{} does not hold a list of servers", path.display()))?;
    edit(servers)?;
    let folder = home.join(".lmkit");
    std::fs::create_dir_all(&folder).map_err(crate::tools::said)?;
    let next = folder.join("mcp.json.new");
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    open.open(&next)
        .and_then(|mut f| f.write_all(format!("{file:#}").as_bytes()))
        .and_then(|()| std::fs::rename(&next, &path))
        .map_err(crate::tools::said)
}

/// A new server, never replacing one of the same name.
pub fn add(home: &Path, name: &str, entry: Value) -> Result<(), String> {
    if name.is_empty() {
        return Err("give the server a name".into());
    }
    change(home, |servers| {
        if servers.contains_key(name) {
            return Err(format!("there is already a server named {name}"));
        }
        servers.insert(name.to_string(), entry);
        Ok(())
    })
}

pub fn remove(home: &Path, name: &str) -> Result<(), String> {
    change(home, |servers| {
        servers.remove(name);
        Ok(())
    })
}

/// Copy another app's server here as it is written there.
pub fn import(home: &Path, name: &str) -> Result<(), String> {
    let entry = sources(home)[1..]
        .iter()
        .find_map(|(_, path, key)| {
            entries(path, key)
                .remove(name)
                .filter(|e| transport(e).is_some())
        })
        .ok_or_else(|| format!("{name} is no longer there"))?;
    add(home, name, entry)
}

/// An `http(s)` address or a command line, as a settings entry.
// shortcut: arguments are split at spaces; quote-aware parsing when one needs it.
pub fn entry(target: &str) -> Option<Value> {
    let mut parts = target.split_whitespace();
    let first = parts.next()?;
    Some(
        if first.starts_with("http://") || first.starts_with("https://") {
            json!({"url": first})
        } else {
            json!({"command": first, "args": parts.collect::<Vec<_>>()})
        },
    )
}

/// The name to offer for a server given only as `target`.
pub fn name_of(target: &str) -> String {
    let first = target.split_whitespace().next().unwrap_or_default();
    let part = match first.split_once("://") {
        Some((_, rest)) => rest.split(['/', ':', '?']).next().unwrap_or_default(),
        None => target
            .split_whitespace()
            .rfind(|p| !p.starts_with('-'))
            .unwrap_or_default(),
    };
    part.rsplit('/').next().unwrap_or_default().to_string()
}

/// Well-known servers, added in one click: name, what it does, command or URL.
/// `npx` and `uvx` fetch and run the package when the server is switched on.
pub const CATALOG: &[(&str, &str, &str)] = &[
    (
        "context7",
        "Current documentation of libraries",
        "https://mcp.context7.com/mcp",
    ),
    (
        "deepwiki",
        "Ask about any public GitHub repository",
        "https://mcp.deepwiki.com/mcp",
    ),
    (
        "huggingface",
        "Search models, datasets and papers",
        "https://huggingface.co/mcp",
    ),
    (
        "playwright",
        "Drive a web browser",
        "npx -y @playwright/mcp@latest",
    ),
    ("fetch", "Read web pages", "uvx mcp-server-fetch"),
    ("git", "Read and search a repository", "uvx mcp-server-git"),
    ("time", "Time and time zones", "uvx mcp-server-time"),
    (
        "memory",
        "Remember facts between chats",
        "npx -y @modelcontextprotocol/server-memory",
    ),
    (
        "thinking",
        "Work through a problem in steps",
        "npx -y @modelcontextprotocol/server-sequential-thinking",
    ),
];

#[derive(Clone, Debug, PartialEq)]
pub struct RemoteTool {
    pub name: String,
    pub description: String,
    pub schema: Value,
    /// The server says it changes nothing.
    pub read_only: bool,
}

/// The message with `id` in a reply body that is JSON or an event stream.
fn answer_in(body: &str, id: u64) -> Option<Value> {
    std::iter::once(body)
        .chain(body.lines().filter_map(|l| l.strip_prefix("data:")))
        .filter_map(|text| serde_json::from_str::<Value>(text.trim()).ok())
        .find(|v| v["id"] == id)
}

fn outcome(mut reply: Value) -> Result<Value, String> {
    match reply.get("error") {
        Some(error) => Err(error["message"]
            .as_str()
            .unwrap_or("the server refused")
            .to_string()),
        None => Ok(reply["result"].take()),
    }
}

enum Link {
    Stdio {
        child: Child,
        input: ChildStdin,
        lines: mpsc::Receiver<String>,
    },
    Http {
        url: String,
        headers: BTreeMap<String, String>,
        session: Option<String>,
    },
}

struct Client {
    link: Link,
    next: u64,
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Link::Stdio { child, .. } = &mut self.link {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Client {
    fn open(transport: &Transport) -> Result<Self, String> {
        let link = match transport {
            Transport::Http { url, headers } => Link::Http {
                url: url.clone(),
                headers: headers.clone(),
                session: None,
            },
            Transport::Stdio { command, args, env } => {
                let mut child = Command::new(command)
                    .args(args)
                    // An app started from the Dock has a bare PATH.
                    .env("PATH", tools::login_path())
                    .envs(env)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|e| format!("cannot start {command}: {e}"))?;
                let pipes = child.stdin.take().zip(child.stdout.take());
                let (input, output) = pipes.ok_or("no pipe to the server")?;
                let (tx, lines) = mpsc::channel();
                std::thread::spawn(move || {
                    let mut said = BufReader::new(output).lines().map_while(Result::ok);
                    let _ = said.try_for_each(|line| tx.send(line));
                });
                Link::Stdio {
                    child,
                    input,
                    lines,
                }
            }
        };
        let mut client = Self { link, next: 0 };
        client.request(
            "initialize",
            json!({
                "protocolVersion": VERSION,
                "capabilities": {},
                "clientInfo": {"name": "lmkit-studio", "version": env!("CARGO_PKG_VERSION")},
            }),
        )?;
        client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        Ok(client)
    }

    /// Send one message; over HTTP the reply body comes back with it.
    fn send(&mut self, message: &Value) -> Result<String, String> {
        match &mut self.link {
            Link::Stdio { input, .. } => {
                writeln!(input, "{message}")
                    .and_then(|()| input.flush())
                    .map_err(gone)?;
                Ok(String::new())
            }
            Link::Http {
                url,
                headers,
                session,
            } => {
                let agent = ureq::Agent::new_with_config(
                    ureq::Agent::config_builder()
                        .timeout_global(Some(WAIT))
                        .build(),
                );
                let mut request = agent
                    .post(url.as_str())
                    .header("Accept", "application/json, text/event-stream")
                    .header("MCP-Protocol-Version", VERSION);
                for (name, value) in headers.iter() {
                    request = request.header(name.as_str(), value.as_str());
                }
                if let Some(id) = session.as_deref() {
                    request = request.header("Mcp-Session-Id", id);
                }
                let mut response = request.send_json(message).map_err(refused)?;
                let given = response.headers().get("mcp-session-id");
                if let Some(id) = given.and_then(|v| v.to_str().ok()) {
                    *session = Some(id.to_string());
                }
                // An event stream stays open: stop at the answer.
                let want = message["id"].as_u64();
                let mut body = String::new();
                let mut reader = BufReader::new(response.body_mut().as_reader());
                loop {
                    let start = body.len();
                    if reader.read_line(&mut body).map_err(crate::tools::said)? == 0 {
                        break;
                    }
                    let line = &body[start..];
                    if line.starts_with("data:")
                        && want.is_some_and(|id| answer_in(line, id).is_some())
                    {
                        break;
                    }
                }
                Ok(body)
            }
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next += 1;
        let id = self.next;
        let body =
            self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        let reply = match &self.link {
            Link::Http { .. } => answer_in(&body, id).ok_or("the server sent no answer")?,
            Link::Stdio { lines, .. } => {
                let until = Instant::now() + WAIT;
                loop {
                    let left = until.saturating_duration_since(Instant::now());
                    let line = lines.recv_timeout(left).map_err(silent)?;
                    // Logs and notifications share the pipe.
                    if let Some(reply) = answer_in(&line, id) {
                        break reply;
                    }
                }
            }
        };
        outcome(reply)
    }

    fn tools(&mut self) -> Result<Vec<RemoteTool>, String> {
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;
        // A server that never ends its pages is cut off.
        for _ in 0..20 {
            let params = cursor.map_or_else(|| json!({}), |c| json!({"cursor": c}));
            let page = self.request("tools/list", params)?;
            for tool in page["tools"].as_array().into_iter().flatten() {
                all.push(RemoteTool {
                    name: tool["name"].as_str().unwrap_or_default().to_string(),
                    description: tool["description"].as_str().unwrap_or_default().to_string(),
                    schema: tool
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| json!({"type": "object"})),
                    read_only: tool["annotations"]["readOnlyHint"] == true,
                });
            }
            cursor = page["nextCursor"].as_str().map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(all)
    }

    fn call(&mut self, name: &str, arguments: Value) -> Result<String, String> {
        let result = self.request("tools/call", json!({"name": name, "arguments": arguments}))?;
        let text = result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|part| {
                part["text"].as_str().map_or_else(
                    || format!("[{}]", part["type"].as_str().unwrap_or("data")),
                    str::to_string,
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        if result["isError"] == true {
            return Err(text);
        }
        Ok(text)
    }
}

/// The name a server's tool goes by with the model: letters, digits and `_`,
/// at most 64 of them.
pub fn tool_name(server: &str, tool: &str) -> String {
    format!("{server}__{tool}")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(64)
        .collect()
}

struct Session {
    client: Arc<Mutex<Client>>,
    tools: Vec<RemoteTool>,
}

/// The servers that are connected, shared by the views and the tool runner.
#[derive(Clone, Default)]
pub struct Hub {
    sessions: Arc<Mutex<HashMap<String, Session>>>,
}

impl Hub {
    fn sessions(&self) -> std::sync::MutexGuard<'_, HashMap<String, Session>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Start (or keep) the connection to `server`; returns how many tools it
    /// offers. Blocks, so call it off the UI thread.
    pub fn connect(&self, server: &Server) -> Result<usize, String> {
        if let Some(session) = self.sessions().get(&server.name) {
            return Ok(session.tools.len());
        }
        let mut client = Client::open(&server.transport)?;
        let tools = client.tools()?;
        let count = tools.len();
        let client = Arc::new(Mutex::new(client));
        self.sessions()
            .insert(server.name.clone(), Session { client, tools });
        Ok(count)
    }

    pub fn disconnect(&self, name: &str) {
        self.sessions().remove(name);
    }

    pub fn count(&self, name: &str) -> Option<usize> {
        self.sessions().get(name).map(|s| s.tools.len())
    }

    /// Definitions of the tools of the connected servers in `names`.
    pub fn definitions(&self, names: &[String]) -> Vec<Value> {
        let sessions = self.sessions();
        names
            .iter()
            .filter_map(|name| Some((name, sessions.get(name)?)))
            .flat_map(|(server, session)| {
                session.tools.iter().map(move |tool| {
                    tools::definition(
                        &tool_name(server, &tool.name),
                        &tool.description,
                        tool.schema.clone(),
                    )
                })
            })
            .collect()
    }

    /// Which server and tool the model means by `full`.
    fn find(&self, full: &str, names: &[String]) -> Option<(Arc<Mutex<Client>>, RemoteTool)> {
        let sessions = self.sessions();
        names.iter().find_map(|server| {
            let session = sessions.get(server)?;
            let tool = session
                .tools
                .iter()
                .find(|t| tool_name(server, &t.name) == full)?;
            Some((session.client.clone(), tool.clone()))
        })
    }

    pub fn read_only(&self, full: &str, names: &[String]) -> bool {
        self.find(full, names)
            .is_some_and(|(_, tool)| tool.read_only)
    }

    /// Run a tool; `None` when no enabled server has it.
    pub fn call(
        &self,
        full: &str,
        names: &[String],
        arguments: &str,
    ) -> Option<Result<String, String>> {
        let (client, tool) = self.find(full, names)?;
        let arguments =
            serde_json::from_str(arguments).map_err(|e| format!("the arguments are not JSON: {e}"));
        Some(arguments.and_then(|arguments| {
            client
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .call(&tool.name, arguments)
                .map(|text| tools::clip(&text))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(home: &Path, path: &str, text: &str) {
        let path = home.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn servers_are_found_in_the_other_apps_settings() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        write(
            h,
            ".claude.json",
            r#"{"mcpServers":{"files":{"command":"npx","args":["-y","fs"],"env":{"A":"1"}},"bad":{}}}"#,
        );
        write(
            h,
            ".config/opencode/opencode.jsonc",
            "{ // mine\n \"mcp\": { \"oc\": {\"type\":\"local\",\"command\":[\"uvx\",\"x\"],\"environment\":{\"B\":\"2\"},}, /* c */ },}",
        );
        write(
            h,
            ".copilot/mcp-config.json",
            r#"{"mcpServers":{"web":{"type":"http","url":"https://e.example/mcp","headers":{"K":"v"}},"files":{"command":"other"}}}"#,
        );
        write(h, ".cursor/mcp.json", "not json");
        let found = read(&sources(h));
        let brief: Vec<(&str, &str, String)> = found
            .iter()
            .map(|s| (s.name.as_str(), s.from, s.target()))
            .collect();
        assert_eq!(
            brief,
            [
                ("files", "Claude Code", "npx -y fs".to_string()),
                ("oc", "opencode", "uvx x".to_string()),
                ("web", "Copilot", "https://e.example/mcp".to_string()),
            ]
        );
        assert!(matches!(&found[1].transport, Transport::Stdio { env, .. } if env["B"] == "2"));
    }

    #[test]
    fn only_added_servers_are_used_and_others_wait_to_be_asked() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        write(
            h,
            ".claude.json",
            r#"{"mcpServers":{"hub":{"command":"npx","args":["x","--api-key","s3cret","--token=abc","--port","1"]}}}"#,
        );
        assert!(installed(h).is_empty());
        let other = importable(h);
        assert_eq!(other.len(), 1);
        assert_eq!(
            other[0].target(),
            "npx x --api-key ••• --token=••• --port 1"
        );
        import(h, "hub").unwrap();
        assert!(importable(h).is_empty());
        assert_eq!(installed(h)[0].transport, other[0].transport);
        assert_eq!(installed(h)[0].from, "LMKit");
        assert!(import(h, "hub").unwrap_err().contains("already"));
        assert!(import(h, "none").unwrap_err().contains("no longer"));
        assert!(add(h, "", json!({})).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = std::fs::metadata(h.join(".lmkit/mcp.json")).unwrap();
            assert_eq!(file.permissions().mode() & 0o777, 0o600);
        }
        remove(h, "hub").unwrap();
        assert!(installed(h).is_empty());

        // A broken or unexpected file is never overwritten.
        for text in ["{ not json", "[1]", r#"{"mcpServers":3}"#] {
            write(h, ".lmkit/mcp.json", text);
            assert!(add(h, "a", json!({"url": "http://x"})).is_err());
            assert_eq!(
                std::fs::read_to_string(h.join(".lmkit/mcp.json")).unwrap(),
                text
            );
        }
        std::fs::write(h.join(".lmkit/mcp.json"), [0xff]).unwrap();
        assert!(add(h, "a", json!({"url": "http://x"})).is_err());
        assert_eq!(std::fs::read(h.join(".lmkit/mcp.json")).unwrap(), [0xff]);
        std::fs::remove_file(h.join(".lmkit/mcp.json")).unwrap();
        std::fs::create_dir(h.join(".lmkit/mcp.json")).unwrap();
        assert!(remove(h, "a").is_err());
    }

    #[test]
    fn typed_and_listed_servers_are_read_and_marked() {
        assert_eq!(entry("  "), None);
        assert_eq!(
            entry("https://a.test/mcp").unwrap()["url"],
            "https://a.test/mcp"
        );
        assert_eq!(
            entry("uvx x --y").unwrap(),
            json!({"command":"uvx","args":["x","--y"]})
        );
        assert_eq!(name_of("https://mcp.a.test:8/mcp?k=1"), "mcp.a.test");
        assert_eq!(name_of("npx -y @scope/server-git --quiet"), "server-git");
        for (name, _, target) in CATALOG {
            assert!(entry(target).is_some(), "{name}");
        }
        let server = |url: &str| Server {
            name: "s".into(),
            from: "LMKit",
            transport: Transport::Http {
                url: url.into(),
                headers: BTreeMap::new(),
            },
        };
        assert_eq!(
            server("https://u:p@h.test/a?key=1").target(),
            "https://h.test/a"
        );
        assert_eq!(server("h.test#x").target(), "h.test");
        assert_eq!(server("https://h.test").target(), "https://h.test");
        for (text, icon) in [
            ("google-chat", "googlechat"),
            ("gcloud x", "googlecloud"),
            ("io.github.github/github-mcp-server", "github"),
            ("uvx mcp-server-git", "git"),
            ("gitlab", "gitlab"),
            ("idea", "intellijidea"),
            ("ideas", "modelcontextprotocol"),
            ("digital", "modelcontextprotocol"),
            ("mygithubserver", "github"),
            ("Hugging Face", "huggingface"),
            ("postgres-mcp", "postgresql"),
            ("leann", "modelcontextprotocol"),
        ] {
            assert_eq!(icon_of(text), icon, "{text}");
        }
        assert_eq!(server("https://linear.app/mcp").icon(), "linear");
    }

    #[test]
    fn comments_go_and_strings_stay() {
        let text = r#"{"a":"//no, /*nor*/ \" ,}", "b":[1,], // yes
        /* and ** this */ }"#;
        let value: Value = serde_json::from_str(&strip_jsonc(text)).unwrap();
        assert_eq!(value, json!({"a": "//no, /*nor*/ \" ,}", "b": [1]}));
    }

    #[test]
    fn variables_are_filled_in() {
        let var = |name: &str| (name == "T").then(|| "v".to_string());
        assert_eq!(expand("a ${T} ${env:T} ${NO} ${", &var), "a v v ${NO} ${");
    }

    #[test]
    fn names_are_safe_for_the_model() {
        assert_eq!(tool_name("my-server", "read.file"), "my_server__read_file");
        assert_eq!(tool_name(&"a".repeat(80), "t").len(), 64);
    }

    /// A server in a few lines of shell: answers by request id.
    #[cfg(unix)]
    fn fake() -> Server {
        let script = r#"
while read -r line; do
  case "$line" in
    *'"initialize"'*) echo 'starting'; echo '{"jsonrpc":"2.0","id":1,"result":{}}' ;;
    *'"tools/list"'*'"cursor"'*) echo '{"jsonrpc":"2.0","id":3,"result":{"tools":[{"name":"bad"}]}}' ;;
    *'"tools/list"'*) echo '{"jsonrpc":"2.0","id":2,"result":{"nextCursor":"n","tools":[{"name":"say","description":"Says","annotations":{"readOnlyHint":true}}]}}' ;;
    *'"say"'*) echo '{"jsonrpc":"2.0","id":4,"result":{"content":[{"type":"text","text":"hello"},{"type":"image"}]}}' ;;
    *'"bad"'*'"x"'*) echo '{"jsonrpc":"2.0","id":5,"result":{"isError":true,"content":[{"type":"text","text":"broke"}]}}' ;;
    *'"bad"'*) echo '{"jsonrpc":"2.0","id":6,"error":{"message":"refused"}}' ;;
  esac
done"#;
        Server {
            name: "s".into(),
            from: "LMKit",
            transport: Transport::Stdio {
                command: "sh".into(),
                args: vec!["-c".into(), script.into()],
                env: BTreeMap::new(),
            },
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_stdio_server_is_listed_and_called() {
        let hub = Hub::default();
        let server = fake();
        let names = vec!["s".to_string(), "gone".to_string()];
        assert_eq!(hub.connect(&server), Ok(2));
        assert_eq!(hub.connect(&server), Ok(2), "the connection is kept");
        assert_eq!(hub.count("s"), Some(2));
        let defined = hub.definitions(&names);
        assert_eq!(defined[0]["function"]["name"], "s__say");
        assert!(hub.read_only("s__say", &names) && !hub.read_only("s__bad", &names));
        assert_eq!(
            hub.call("s__say", &names, "{}"),
            Some(Ok("hello\n[image]".into()))
        );
        assert_eq!(
            hub.call("s__bad", &names, r#"{"x":1}"#),
            Some(Err("broke".into()))
        );
        assert_eq!(
            hub.call("s__bad", &names, "{}"),
            Some(Err("refused".into()))
        );
        assert!(
            hub.call("s__say", &names, "{")
                .unwrap()
                .unwrap_err()
                .contains("JSON")
        );
        assert_eq!(hub.call("s__say", &[], "{}"), None, "switched off");
        hub.disconnect("s");
        assert_eq!(hub.count("s"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_server_that_cannot_run_or_quits_says_so() {
        let server = |command: &str| Server {
            name: "s".into(),
            from: "LMKit",
            transport: Transport::Stdio {
                command: command.into(),
                args: Vec::new(),
                env: BTreeMap::new(),
            },
        };
        let hub = Hub::default();
        assert!(
            hub.connect(&server("/no/such/server"))
                .unwrap_err()
                .contains("cannot start")
        );
        let quit = hub.connect(&server("true")).unwrap_err();
        assert!(
            quit.contains("stopped") || quit.contains("went away"),
            "{quit}"
        );
    }

    #[test]
    fn an_http_server_answers_in_json_or_events() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(String::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            use std::io::Read;
            for mut stream in listener.incoming().flatten() {
                let mut request = [0; 8192];
                let mut text = String::new();
                while !text.contains("\"jsonrpc\"") || !text.trim_end().ends_with('}') {
                    let n = stream.read(&mut request).unwrap_or(0);
                    assert!(n > 0, "the request ended early");
                    text.push_str(&String::from_utf8_lossy(&request[..n]));
                }
                log.lock().unwrap().push_str(&text);
                let compact: String = text.split_whitespace().collect();
                let body = if compact.contains("tools/list") {
                    "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{\"name\":\"t\"}]}}\n\n"
                } else {
                    r#"{"jsonrpc":"2.0","id":1,"result":{}}"#
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nMcp-Session-Id: abc\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let http = |url: String| Server {
            name: "h".into(),
            from: "LMKit",
            transport: Transport::Http {
                url,
                headers: BTreeMap::from([("X-Key".to_string(), "k".to_string())]),
            },
        };
        let hub = Hub::default();
        assert_eq!(hub.connect(&http(url)), Ok(1));
        let requests = seen.lock().unwrap().to_ascii_lowercase();
        assert!(requests.contains("x-key: k") && requests.contains("mcp-session-id: abc"));
        let other = Hub::default();
        assert!(other.connect(&http("http://127.0.0.1:1/".into())).is_err());

        let plain = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", plain.local_addr().unwrap());
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for mut stream in plain.incoming().flatten() {
                let _ = stream.read(&mut [0; 8192]);
                let body = r#"{"jsonrpc":"2.0","id":1,"result":{}}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        // Its tool list never matches the question, so it is not connected.
        assert!(other.connect(&http(url)).is_err());
    }

    #[test]
    fn each_system_has_its_settings_folder_and_failures_are_worded() {
        assert_eq!(support_dir("macos"), "Library/Application Support");
        assert_eq!(support_dir("windows"), "AppData/Roaming");
        assert_eq!(support_dir("linux"), ".config");
        assert!(gone(std::io::Error::other("x")).ends_with("went away: x"));
        assert!(refused(ureq::Error::StatusCode(403)).contains("sign-in"));
        assert!(refused(ureq::Error::StatusCode(500)).contains("500"));
        assert!(silent(mpsc::RecvTimeoutError::Timeout).contains("did not answer"));
        assert!(silent(mpsc::RecvTimeoutError::Disconnected).contains("stopped"));
        let entry = json!({"command": "run", "args": ["${PATH}"]});
        assert!(matches!(
            transport(&entry),
            Some(Transport::Stdio { args, .. }) if args != ["${PATH}"]
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_dropped_server_is_stopped_even_if_it_would_linger() {
        let dir = tempfile::tempdir().unwrap();
        let pid = dir.path().join("pid");
        let script = format!(
            r#"echo $$ > {}
while read -r line; do
  case "$line" in
    *'"initialize"'*) echo '{{"jsonrpc":"2.0","id":1,"result":{{}}}}' ;;
    *'"tools/list"'*) echo '{{"jsonrpc":"2.0","id":2,"result":{{"tools":[]}}}}' ;;
  esac
done
exec sleep 30"#,
            pid.display()
        );
        let hub = Hub::default();
        hub.connect(&Server {
            name: "s".into(),
            from: "LMKit",
            transport: Transport::Stdio {
                command: "sh".into(),
                args: vec!["-c".into(), script],
                env: BTreeMap::new(),
            },
        })
        .unwrap();
        hub.disconnect("s");
        let shell = std::fs::read_to_string(&pid).unwrap();
        let alive = std::process::Command::new("kill")
            .args(["-0", shell.trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!alive.success(), "the server outlived its connection");
    }

    #[test]
    fn an_event_stream_is_read_past_other_events_to_the_answer() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut request = [0; 8192];
                std::thread::sleep(std::time::Duration::from_millis(50));
                let n = stream.read(&mut request).unwrap_or(0);
                let asked = String::from_utf8_lossy(&request[..n]).into_owned();
                let answer = if asked.contains("tools/list") {
                    r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[]}}"#
                } else {
                    r#"{"jsonrpc":"2.0","id":1,"result":{}}"#
                };
                let other = r#"{"jsonrpc":"2.0","method":"progress"}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {other}\n\ndata: {answer}\n\n"
                );
            }
        });
        let server = Server {
            name: "h".into(),
            from: "LMKit",
            transport: Transport::Http {
                url,
                headers: BTreeMap::new(),
            },
        };
        assert_eq!(Hub::default().connect(&server), Ok(0));
    }
}
