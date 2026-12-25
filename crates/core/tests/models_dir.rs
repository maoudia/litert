//! A binary of its own: it changes the process environment.

use lmkit_core::config::apply_models_dir;

#[test]
fn the_chosen_model_folder_reaches_litert_lm() {
    let state = tempfile::tempdir().unwrap();
    std::fs::write(
        state.path().join("config.toml"),
        "models_dir = \"/chosen/models\"\n",
    )
    .unwrap();
    // SAFETY: the only test of this binary, so nothing else reads the environment.
    unsafe {
        std::env::set_var("LMKIT_STATE_DIR", state.path());
        std::env::remove_var("LITERT_LM_DIR");
    }
    apply_models_dir();
    assert_eq!(std::env::var("LITERT_LM_DIR").unwrap(), "/chosen/models");
}
