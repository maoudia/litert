//! Headless UI test support: a throwaway environment (state directory, fake
//! `litert-lm` script, local HTTP stand-in for the server and the catalog)
//! and helpers that drive views the way a user does.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{Modifiers, VisualTestContext, px, size};

use super::Env;

/// The platform's main shortcut modifier.
pub const PRIMARY: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};

/// What the stand-in answers: status line and body for a request path.
type Route = Box<dyn Fn(&str) -> (u16, String) + Send>;

/// A request without its whitespace: the client pretty-prints JSON.
pub fn compact(request: &str) -> String {
    request.split_whitespace().collect()
}

/// The server and catalog answers of a healthy install.
fn healthy(request: &str) -> (u16, String) {
    let body = if request.starts_with("GET /v1/models") {
        r#"{"data":[{"id":"alpha"}]}"#.to_string()
    } else if compact(request).contains(r#""stream":true"#) {
        [
            r#"data: {"choices":[{"delta":{"content":"Hello **there**"}}]}"#,
            r#"data: {"choices":[],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#,
            "data: [DONE]",
            "",
        ]
        .join("\n\n")
    } else if request.starts_with("POST /v1/chat/completions") {
        r#"{"choices":[{"message":{"content":"hi"}}]}"#.to_string()
    } else {
        "[]".to_string()
    };
    (200, body)
}

fn answer(mut stream: TcpStream, route: &Mutex<Route>, seen: &Mutex<Vec<String>>) {
    let mut request = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        let n = stream.read(&mut chunk).unwrap_or(0);
        request.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&request);
        let complete = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
            let length = head
                .lines()
                .find_map(|l| {
                    let (name, value) = l.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            body.len() >= length
        });
        if n == 0 || complete {
            break;
        }
    }
    let request = String::from_utf8_lossy(&request).into_owned();
    let (status, body) = route.lock().unwrap()(&request);
    seen.lock().unwrap().push(request);
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

pub struct Sandbox {
    pub dir: tempfile::TempDir,
    pub env: Env,
    route: Arc<Mutex<Route>>,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Sandbox {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let route: Arc<Mutex<Route>> = Arc::new(Mutex::new(Box::new(healthy)));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (r, s) = (route.clone(), seen.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                answer(stream, &r, &s);
            }
        });
        std::fs::write(state.join("config.toml"), format!("port = {port}\n")).unwrap();
        let env = Env {
            state_dir: Ok(state),
            bin_env: Some(dir.path().join("litert-lm").display().to_string()),
            model_env: Some("alpha".into()),
            home: dir.path().join("home"),
            cwd: dir.path().to_path_buf(),
            catalog_api: format!("http://127.0.0.1:{port}/api/models"),
            cli_base: Some(dir.path().join("cli")),
        };
        let sandbox = Self {
            dir,
            env,
            route,
            seen,
        };
        sandbox.script();
        sandbox.models(&["alpha", "beta"]);
        sandbox
    }

    /// The fake CLI: `list` prints `list.txt`, `serve` stays alive (under its own
    /// name, which the supervisor checks before stopping it), and a
    /// `fail` file makes every other command exit non-zero.
    fn script(&self) {
        let d = self.dir.path().display();
        let script = format!(
            "#!/bin/sh\necho \"$@\" >> \"{d}/argv.txt\"\n\
             if [ \"$1\" = serve ]; then i=0; while [ $i -lt 300 ]; do sleep 0.2; i=$((i+1)); done; exit 0; fi\n\
             if [ -f \"{d}/fail\" ]; then echo boom >&2; exit 1; fi\n\
             if [ \"$1\" != list ]; then echo ok; exit 0; fi\n\
             if [ $(grep -c '^list' \"{d}/argv.txt\") -gt 20 ]; then echo looping >&2; exit 1; fi\n\
             cat \"{d}/list.txt\"\n"
        );
        let path = self.dir.path().join("litert-lm");
        std::fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    pub fn models(&self, ids: &[&str]) {
        let rows: String = ids
            .iter()
            .map(|id| format!("{id} 1.0 GB 2026-12-22 10:00:00\n"))
            .collect();
        let table = format!("ID SIZE MODIFIED\n{rows}");
        std::fs::write(self.dir.path().join("list.txt"), table).unwrap();
    }

    /// Make the fake CLI fail (or work again).
    pub fn fail_cli(&self, fail: bool) {
        let marker = self.dir.path().join("fail");
        if fail {
            std::fs::write(marker, "").unwrap();
        } else {
            let _ = std::fs::remove_file(marker);
        }
    }

    /// Replace the HTTP answers.
    pub fn serve(&self, route: impl Fn(&str) -> (u16, String) + Send + 'static) {
        *self.route.lock().unwrap() = Box::new(route);
    }

    pub fn state(&self) -> PathBuf {
        self.env.state_dir.clone().unwrap()
    }

    /// Every command the fake CLI ran, one per line.
    pub fn argv(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("argv.txt")).unwrap_or_default()
    }

    pub fn requests(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // Never leave a fake server behind.
        if let Ok(state) = &self.env.state_dir {
            let _ = lmkit_core::supervisor::stop(state);
        }
    }
}

/// A window tall and wide enough that nothing is scrolled out of reach.
pub fn roomy(cx: &mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.simulate_resize(size(px(1600.), px(5000.)));
    cx.run_until_parked();
}

/// Run the app until `done`, letting real processes and sockets finish.
#[track_caller]
pub fn settle(cx: &mut VisualTestContext, mut done: impl FnMut(&mut VisualTestContext) -> bool) {
    // Generous: it only matters when something is broken, and a loaded
    // machine runs the fake server's processes slowly.
    for _ in 0..3000 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the app never reached the expected state");
}

pub fn shown(cx: &mut VisualTestContext, selector: impl Into<String>) -> bool {
    let selector: &'static str = Box::leak(selector.into().into_boxed_str());
    cx.debug_bounds(selector).is_some()
}

#[track_caller]
pub fn click(cx: &mut VisualTestContext, selector: impl Into<String>) {
    let selector: &'static str = Box::leak(selector.into().into_boxed_str());
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("nothing on screen matches {selector}"));
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.run_until_parked();
}
