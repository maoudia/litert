//! Fuzzes the config TOML parser (`toml::from_str::<FileConfig>`), the same
//! parse `lmkit_core::config::load` runs on a user-supplied config.toml.
//! `FileConfig` has `deny_unknown_fields`, so rejected inputs exercise the
//! error path too — robustness, not success, is the point.

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };
    let _ = toml::from_str::<lmkit_core::config::FileConfig>(s);
});
