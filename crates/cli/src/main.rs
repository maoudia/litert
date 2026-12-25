fn main() -> std::process::ExitCode {
    lmkit_core::config::apply_models_dir();
    lmkit_cli::run(std::env::args_os())
}
