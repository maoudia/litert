//! CLI surface: clap definitions and the dispatch wiring them to the server
//! lifecycle, HTTP client, logs, and REPL. Everything side-effecting goes
//! through [`Ctx`], so tests drive the whole CLI without touching the real
//! HOME, stdin/stdout, or the network.

use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::Shell;

use crate::{api, config, logs, repl, server};

/// The parts of the world the dispatcher touches: state dir, env-derived
/// defaults, and the IO streams. Tests build this by hand.
pub struct Ctx {
    pub state_dir: PathBuf,
    /// `$LITERT_LM_BIN`
    pub bin: Option<String>,
    /// `$LITERT_LM_MODEL`
    pub model: Option<String>,
    pub stdin: Box<dyn BufRead>,
    pub stdin_is_tty: bool,
    pub out: Box<dyn Write>,
    pub err: Box<dyn Write>,
    /// Stops `logs --follow`; set by tests, reserved for signal handling.
    pub interrupt: Arc<AtomicBool>,
    /// How long `start --wait` polls for readiness.
    pub ready_timeout: std::time::Duration,
    /// Grace period `stop` gives the server to exit after SIGTERM.
    pub stop_grace: std::time::Duration,
}

/// Build a [`Ctx`] from the real environment.
pub fn ctx_from_env() -> Result<Ctx, String> {
    Ok(Ctx {
        state_dir: server::state_dir()?,
        bin: std::env::var("LITERT_LM_BIN").ok(),
        model: std::env::var("LITERT_LM_MODEL").ok(),
        stdin: Box::new(std::io::BufReader::new(std::io::stdin())),
        stdin_is_tty: std::io::stdin().is_terminal(),
        out: Box::new(std::io::stdout()),
        err: Box::new(std::io::stderr()),
        interrupt: Arc::new(AtomicBool::new(false)),
        ready_timeout: server::READY_TIMEOUT,
        stop_grace: server::STOP_GRACE,
    })
}

/// Parse and run against the real environment.
pub fn run(args: impl IntoIterator<Item = std::ffi::OsString>) -> ExitCode {
    match ctx_from_env() {
        Ok(mut ctx) => run_with(&mut ctx, args),
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Parse and run against an injected context.
pub fn run_with(ctx: &mut Ctx, args: impl IntoIterator<Item = std::ffi::OsString>) -> ExitCode {
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(err) => {
            // Help and version go to stdout; usage errors to stderr.
            let _ = if err.use_stderr() {
                write!(ctx.err, "{err}")
            } else {
                write!(ctx.out, "{err}")
            };
            return ExitCode::from(err.exit_code() as u8);
        }
    };
    match dispatch(ctx, &cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let _ = writeln!(ctx.err, "error: {err}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Parser)]
#[command(
    name = "litert-cli",
    version,
    about = "Start, stop and chat with the LiteRT-LM server"
)]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start the server in the background
    Start {
        /// litert-lm binary (default: $LITERT_LM_BIN, else `litert-lm` on PATH)
        #[arg(long)]
        binary: Option<String>,
        /// Config file for `litert-lm serve` (e.g. an NPU backend config)
        #[arg(long)]
        config: Option<String>,
        /// Host to bind (default: 127.0.0.1, or `host` in config.toml)
        #[arg(long)]
        host: Option<String>,
        /// Port to bind (default: 9379, or `port` in config.toml)
        #[arg(long)]
        port: Option<u16>,
        /// Wait until the server answers before returning
        #[arg(long)]
        wait: bool,
    },
    /// Stop the server started with `litert-cli start`
    Stop,
    /// Show server status and loaded models
    Status {
        /// Host the server runs on
        #[arg(long)]
        host: Option<String>,
        /// Port the server runs on
        #[arg(long)]
        port: Option<u16>,
    },
    /// Run the server in the foreground (no pid file; Ctrl-C to stop)
    Serve {
        /// litert-lm binary (default: $LITERT_LM_BIN, else `litert-lm` on PATH)
        #[arg(long)]
        binary: Option<String>,
        /// Config file for `litert-lm serve`
        #[arg(long)]
        config: Option<String>,
        /// Host to bind
        #[arg(long)]
        host: Option<String>,
        /// Port to bind
        #[arg(long)]
        port: Option<u16>,
    },
    /// Send a chat completion to a running server (no prompt: interactive)
    Chat {
        /// Prompt (read from stdin when omitted and stdin is piped)
        prompt: Option<String>,
        /// Model path, registry id, or name (default: $LITERT_LM_MODEL,
        /// config.toml, or the single registered model)
        #[arg(long)]
        model: Option<String>,
        /// System prompt (or `system` in config.toml)
        #[arg(long)]
        system: Option<String>,
        /// Cap on generated tokens
        #[arg(long)]
        max_tokens: Option<u32>,
        /// Backend hint appended to the model (e.g. cpu, gpu, npu)
        #[arg(long)]
        backend: Option<String>,
        /// Stream tokens as they are generated
        #[arg(long)]
        stream: bool,
        /// Server host
        #[arg(long)]
        host: Option<String>,
        /// Server port
        #[arg(long)]
        port: Option<u16>,
    },
    /// Send an embedding request to a running server
    Embed {
        /// Text to embed (read from stdin when omitted)
        input: Option<String>,
        /// Embedding model (default: $LITERT_LM_MODEL, config.toml, or the
        /// single registered model)
        #[arg(long)]
        model: Option<String>,
        /// Backend hint appended to the model
        #[arg(long)]
        backend: Option<String>,
        /// Server host
        #[arg(long)]
        host: Option<String>,
        /// Server port
        #[arg(long)]
        port: Option<u16>,
    },
    /// Print the server log
    Logs {
        /// Follow new lines as they are written
        #[arg(short, long)]
        follow: bool,
    },
    /// Manage models in the local registry (passthrough to litert-lm)
    Model {
        #[command(subcommand)]
        cmd: ModelCmd,
    },
    /// Print a shell completion script
    Completions {
        /// Target shell
        shell: Shell,
    },
}

#[derive(Subcommand)]
enum ModelCmd {
    /// List models in the local registry
    List,
    /// Import a model into the registry (local path or Hugging Face repo)
    Import {
        /// Path to a .litertlm file, or the file name when using
        /// --from-huggingface-repo
        source: String,
        /// Registry id (default: the source file name)
        id: Option<String>,
        /// Hugging Face repo, e.g. litert-community/gemma-4-E2B-it-litert-lm
        #[arg(long)]
        from_huggingface_repo: Option<String>,
        /// Hugging Face token for private repos
        #[arg(long)]
        huggingface_token: Option<String>,
    },
    /// Delete a model from the registry
    Delete {
        /// Registry id
        id: String,
    },
    /// Rename a model in the registry
    Rename {
        /// Current registry id
        old: String,
        /// New registry id
        new_id: String,
    },
}

fn dispatch(ctx: &mut Ctx, cli: &Cli) -> Result<(), Box<dyn std::error::Error>> {
    match &cli.command {
        Command::Start {
            binary,
            config,
            host,
            port,
            wait,
        } => {
            let cfg = config::load(&config::path(&ctx.state_dir))?;
            let host = host
                .as_deref()
                .or(cfg.host.as_deref())
                .unwrap_or(server::DEFAULT_HOST);
            let port = port.or(cfg.port).unwrap_or(server::DEFAULT_PORT);
            let wait_timeout = wait.then_some(ctx.ready_timeout);
            let pid = server::start(
                binary.as_deref(),
                ctx.bin.as_deref(),
                config.as_deref(),
                host,
                port,
                wait_timeout,
                &ctx.state_dir,
            )?;
            writeln!(ctx.out, "started (pid {pid})")?;
            writeln!(
                ctx.out,
                "log: {}",
                server::log_file(&ctx.state_dir).display()
            )?;
            if *wait {
                writeln!(ctx.out, "ready at {host}:{port}")?;
            }
            Ok(())
        }
        Command::Stop => {
            match server::stop_with_grace(&ctx.state_dir, ctx.stop_grace)? {
                true => writeln!(ctx.out, "stopped")?,
                false => writeln!(ctx.out, "server was not running")?,
            }
            Ok(())
        }
        Command::Status { host, port } => {
            let cfg = config::load(&config::path(&ctx.state_dir))?;
            let host = host
                .as_deref()
                .or(cfg.host.as_deref())
                .unwrap_or(server::DEFAULT_HOST);
            let port = port.or(cfg.port).unwrap_or(server::DEFAULT_PORT);
            let addr = format!("{host}:{port}");
            match server::status(&ctx.state_dir)? {
                Some(pid) => writeln!(ctx.out, "server: running (pid {pid}) at {addr}")?,
                None if server::port_open(host, port) => writeln!(
                    ctx.out,
                    "server: {addr} answering but no pid file (started outside litert-cli?)"
                )?,
                None => {
                    writeln!(ctx.out, "server: not running")?;
                    return Ok(());
                }
            }
            if let Ok(ids) = api::models(host, port)
                && !ids.is_empty()
            {
                writeln!(ctx.out, "models:")?;
                for id in ids {
                    writeln!(ctx.out, "  {id}")?;
                }
            }
            Ok(())
        }
        Command::Serve {
            binary,
            config,
            host,
            port,
        } => {
            let cfg = config::load(&config::path(&ctx.state_dir))?;
            let host = host
                .as_deref()
                .or(cfg.host.as_deref())
                .unwrap_or(server::DEFAULT_HOST);
            let port = port.or(cfg.port).unwrap_or(server::DEFAULT_PORT);
            server::serve(
                binary.as_deref(),
                ctx.bin.as_deref(),
                config.as_deref(),
                host,
                port,
            )?;
            Ok(())
        }
        Command::Chat {
            prompt,
            model,
            system,
            max_tokens,
            backend,
            stream,
            host,
            port,
        } => {
            let cfg = config::load(&config::path(&ctx.state_dir))?;
            let host = host
                .as_deref()
                .or(cfg.host.as_deref())
                .unwrap_or(server::DEFAULT_HOST);
            let port = port.or(cfg.port).unwrap_or(server::DEFAULT_PORT);
            let model_str = resolve_model(
                model.as_deref(),
                ctx.model.as_deref(),
                cfg.model.as_deref(),
                host,
                port,
            )?;
            let model_str = with_backend(&model_str, backend.as_deref().or(cfg.backend.as_deref()));
            let system = system.as_deref().or(cfg.system.as_deref());
            let max_tokens = max_tokens.or(cfg.max_tokens);
            match prompt {
                // No prompt and a terminal: interactive session.
                None if ctx.stdin_is_tty => {
                    repl::run(
                        host,
                        port,
                        &model_str,
                        system,
                        max_tokens,
                        *stream,
                        &mut ctx.stdin,
                        &mut ctx.out,
                    )?;
                    Ok(())
                }
                _ => {
                    let prompt = read_prompt(ctx, prompt.as_deref())?;
                    api::send_turn(
                        host,
                        port,
                        &model_str,
                        &prompt,
                        system,
                        max_tokens,
                        *stream,
                        &mut ctx.out,
                    )
                }
            }
        }
        Command::Embed {
            input,
            model,
            backend,
            host,
            port,
        } => {
            let cfg = config::load(&config::path(&ctx.state_dir))?;
            let host = host
                .as_deref()
                .or(cfg.host.as_deref())
                .unwrap_or(server::DEFAULT_HOST);
            let port = port.or(cfg.port).unwrap_or(server::DEFAULT_PORT);
            let model_str = resolve_model(
                model.as_deref(),
                ctx.model.as_deref(),
                cfg.model.as_deref(),
                host,
                port,
            )?;
            let model_str = with_backend(&model_str, backend.as_deref().or(cfg.backend.as_deref()));
            let text = read_prompt(ctx, input.as_deref())?;
            let embedding = api::embed(host, port, &model_str, &text)?;
            writeln!(ctx.out, "{embedding}")?;
            Ok(())
        }
        Command::Logs { follow } => {
            let path = server::log_file(&ctx.state_dir);
            if *follow {
                logs::follow(&path, &mut ctx.out, &ctx.interrupt)?;
            } else {
                logs::print(&path, &mut ctx.out)?;
            }
            Ok(())
        }
        Command::Model { cmd } => {
            let bin = server::resolve_binary(None, ctx.bin.as_deref());
            let args: Vec<&str> = match cmd {
                ModelCmd::List => vec!["list"],
                ModelCmd::Import {
                    source,
                    id,
                    from_huggingface_repo,
                    huggingface_token,
                } => {
                    let mut a = vec!["import", source.as_str()];
                    if let Some(id) = id {
                        a.push(id);
                    }
                    if let Some(repo) = from_huggingface_repo {
                        a.extend(["--from-huggingface-repo", repo]);
                    }
                    if let Some(token) = huggingface_token {
                        a.extend(["--huggingface-token", token]);
                    }
                    a
                }
                ModelCmd::Delete { id } => vec!["delete", id],
                ModelCmd::Rename { old, new_id } => vec!["rename", old, new_id],
            };
            server::passthrough(&bin, &args)?;
            Ok(())
        }
        Command::Completions { shell } => {
            clap_complete::generate(*shell, &mut Cli::command(), "litert-cli", &mut ctx.out);
            Ok(())
        }
    }
}

/// Read the prompt from the argument or stdin; reject empty input.
fn read_prompt(ctx: &mut Ctx, prompt: Option<&str>) -> Result<String, Box<dyn std::error::Error>> {
    let text = match prompt {
        Some(p) => p.to_string(),
        None => {
            let mut buf = String::new();
            loop {
                let mut line = String::new();
                let n = ctx.stdin.read_line(&mut line)?;
                if n == 0 {
                    break;
                }
                buf.push_str(&line);
            }
            buf
        }
    };
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("empty prompt".into());
    }
    Ok(text)
}

/// Flag > `$LITERT_LM_MODEL` > config.toml > the single registered model.
fn resolve_model(
    explicit: Option<&str>,
    from_env: Option<&str>,
    from_config: Option<&str>,
    host: &str,
    port: u16,
) -> Result<String, String> {
    if let Some(m) = explicit.or(from_env).or(from_config) {
        return Ok(m.to_string());
    }
    let ids = api::models(host, port)?;
    match pick_single(&ids) {
        Some(m) => Ok(m.to_string()),
        None if ids.is_empty() => Err("no model: nothing registered yet; import one with: \
             litert-cli model import --from-huggingface-repo \
             litert-community/gemma-4-E2B-it-litert-lm \
             gemma-4-E2B-it.litertlm gemma4-e2b"
            .into()),
        None => Err(format!(
            "no model: {} registered ({}); pass --model <model>",
            ids.len(),
            ids.join(", ")
        )),
    }
}

fn pick_single(ids: &[String]) -> Option<&str> {
    match ids {
        [one] => Some(one),
        _ => None,
    }
}

/// Append the backend hint the way the server expects: `model,backend`.
fn with_backend(model: &str, backend: Option<&str>) -> String {
    if let Some(b) = backend.filter(|b| !b.is_empty()) {
        format!("{model},{b}")
    } else {
        model.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_single_model() {
        let one = vec!["only".to_string()];
        assert_eq!(pick_single(&one), Some("only"));
        assert_eq!(pick_single(&[]), None);
        assert_eq!(pick_single(&["a".to_string(), "b".to_string()]), None);
    }

    #[test]
    fn backend_suffix_appended() {
        assert_eq!(with_backend("m.litertlm", Some("gpu")), "m.litertlm,gpu");
        assert_eq!(with_backend("m.litertlm", Some("")), "m.litertlm");
        assert_eq!(with_backend("m.litertlm", None), "m.litertlm");
    }
}
