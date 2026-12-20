mod api;
mod server;

use std::io::Read;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "litert-cli",
    version,
    about = "Start, stop and chat with the LiteRT-LM server"
)]
struct Cli {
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
        /// Host to bind
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// Port to bind
        #[arg(long, default_value_t = 9379)]
        port: u16,
    },
    /// Stop the server started with `litert-cli start`
    Stop,
    /// Show server status and loaded models
    Status {
        /// Host the server runs on
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// Port the server runs on
        #[arg(long, default_value_t = 9379)]
        port: u16,
    },
    /// Send a chat completion to a running server
    Chat {
        /// Prompt (read from stdin when omitted)
        prompt: Option<String>,
        /// Model path or name (default: $LITERT_LM_MODEL)
        #[arg(long, env = "LITERT_LM_MODEL")]
        model: Option<String>,
        /// System prompt
        #[arg(long)]
        system: Option<String>,
        /// Cap on generated tokens
        #[arg(long)]
        max_tokens: Option<u32>,
        /// Server host
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// Server port
        #[arg(long, default_value_t = 9379)]
        port: u16,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli.command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<(), String> {
    match command {
        Command::Start {
            binary,
            config,
            host,
            port,
        } => {
            let pid = server::start(binary.as_deref(), config.as_deref(), &host, port)?;
            println!("started (pid {pid})");
            if let Ok(log) = server::log_file() {
                println!("log: {}", log.display());
            }
            Ok(())
        }
        Command::Stop => {
            match server::stop()? {
                true => println!("stopped"),
                false => println!("server was not running"),
            }
            Ok(())
        }
        Command::Status { host, port } => status(&host, port),
        Command::Chat {
            prompt,
            model,
            system,
            max_tokens,
            host,
            port,
        } => {
            let prompt = match prompt {
                Some(prompt) => prompt,
                None => {
                    let mut buf = String::new();
                    std::io::stdin()
                        .read_to_string(&mut buf)
                        .map_err(|e| e.to_string())?;
                    buf
                }
            };
            let prompt = prompt.trim();
            if prompt.is_empty() {
                return Err("empty prompt".into());
            }
            let Some(model) = model else {
                return Err(
                    "no model: pass --model <model.litertlm> or set LITERT_LM_MODEL".into(),
                );
            };
            let reply = api::chat(&host, port, &model, prompt, system.as_deref(), max_tokens)?;
            println!("{reply}");
            Ok(())
        }
    }
}

fn status(host: &str, port: u16) -> Result<(), String> {
    let addr = format!("{host}:{port}");
    match server::status()? {
        Some(pid) => println!("server: running (pid {pid}) at {addr}"),
        None if server::port_open(host, port) => {
            println!("server: {addr} answering but no pid file (started outside litert-cli?)");
        }
        None => {
            println!("server: not running");
            return Ok(());
        }
    }
    if let Ok(ids) = api::models(host, port)
        && !ids.is_empty()
    {
        println!("models:");
        for id in ids {
            println!("  {id}");
        }
    }
    Ok(())
}
