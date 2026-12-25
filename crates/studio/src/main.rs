#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    lmkit_core::config::apply_models_dir();
    lmkit_studio::ui::run();
}
