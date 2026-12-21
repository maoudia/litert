//! Fuzzes the SSE delta parser (`lmkit_core::openai::delta_content`), which
//! parses server-supplied payloads from an OpenAI-compatible stream.
//!
//! Inputs reach `delta_content` after `sse_loop` strips the `data:` prefix,
//! so the corpus seeds are post-strip payloads.

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };
    let _ = lmkit_core::openai::delta_content(s);
});
