//! Model loading logic, UI-agnostic. The server takes the backend as part of
//! the model name (`id,npu`) and loads on first request; it has no API to
//! report or unload what it holds, so the app remembers it.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Gpu,
    Npu,
    Cpu,
}

impl Backend {
    /// Order "Auto" tries them; a wrong backend fails in well under a second.
    pub const AUTO: [Backend; 3] = [Backend::Gpu, Backend::Npu, Backend::Cpu];

    pub fn id(self) -> &'static str {
        match self {
            Backend::Gpu => "gpu",
            Backend::Npu => "npu",
            Backend::Cpu => "cpu",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Backend::Gpu => "GPU",
            Backend::Npu => "NPU",
            Backend::Cpu => "CPU",
        }
    }
}

/// `"id,npu"` → `("id", Some(Npu))`.
pub fn split_spec(spec: &str) -> (&str, Option<Backend>) {
    let (id, backend) = spec.split_once(',').unwrap_or((spec, ""));
    (id, Backend::AUTO.into_iter().find(|b| b.id() == backend))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRow {
    pub id: String,
    pub size: String,
    pub modified: String,
    /// The accelerators this build was made for.
    pub runs: &'static [Backend],
}

/// What a model file can run on, from the sections named in its header: an
/// NPU build carries compiled `tf_lite_aux` parts, an `-it-gpu` build the
/// GPU-only "artisan" decoder, and a portable one neither. An unreadable file rules
/// nothing out.
pub fn supported(header: &[u8]) -> &'static [Backend] {
    let has = |name: &[u8]| header.windows(name.len()).any(|w| w == name);
    if !header.starts_with(b"LITERTLM") {
        &Backend::AUTO
    } else if has(b"tf_lite_aux") {
        &[Backend::Npu]
    } else if has(b"artisan") {
        &[Backend::Gpu]
    } else {
        &[Backend::Gpu, Backend::Cpu]
    }
}

/// One line about an installed model: size, context, where it runs and what
/// it takes. `info` is absent until the CLI has described it.
pub fn details(size: &str, runs: &[Backend], info: Option<&Info>) -> String {
    let mut parts = vec![size.to_string()];
    if let Some(n) = info.and_then(|i| i.context) {
        parts.push(format!("{}k context", n / 1024));
    }
    let labels: Vec<&str> = runs.iter().map(|b| b.label()).collect();
    parts.push(labels.join("/"));
    if let Some(info) = info {
        let can = [
            (info.vision, "vision"),
            (info.audio, "audio"),
            (info.tools, "tools"),
            (info.thinking, "thinking"),
        ];
        parts.extend(can.iter().filter(|(on, _)| *on).map(|(_, w)| w.to_string()));
    }
    parts.join(" · ")
}

/// [`supported`] for a file on disk; the header sits in its first 16 KB.
pub fn runs_of(model: &Path) -> &'static [Backend] {
    use std::io::Read;
    let mut header = Vec::new();
    let _ =
        std::fs::File::open(model).and_then(|file| file.take(16 * 1024).read_to_end(&mut header));
    supported(&header)
}

/// The backend buttons for a model: only what works, and "Auto" only when
/// there is something to choose between.
pub fn choices(runs: &[Backend]) -> Vec<(Option<Backend>, &'static str, &'static str)> {
    let auto = (runs.len() > 1).then_some((None, "spark", "Auto"));
    auto.into_iter()
        .chain(runs.iter().map(|b| (Some(*b), b.id(), b.label())))
        .collect()
}

/// `spec` moved to an accelerator its model supports, so a default that
/// cannot work is never requested.
pub fn fit(spec: String, rows: &[ModelRow]) -> String {
    let (id, backend) = split_spec(&spec);
    match rows.iter().find(|row| row.id == id) {
        Some(row) if !backend.is_some_and(|b| row.runs.contains(&b)) => {
            format!("{id},{}", row.runs[0].id())
        }
        _ => spec,
    }
}

/// Rows of `litert-lm list`: everything after the `ID SIZE MODIFIED` header.
pub fn parse_list(text: &str) -> Vec<ModelRow> {
    text.lines()
        .skip_while(|l| !l.trim_start().starts_with("ID "))
        .skip(1)
        .filter_map(|line| {
            let w: Vec<&str> = line.split_whitespace().collect();
            (w.len() >= 5).then(|| ModelRow {
                id: w[0].to_string(),
                size: format!("{} {}", w[1], w[2]),
                modified: format!("{} {}", w[3], w[4]),
                runs: &Backend::AUTO,
            })
        })
        .collect()
}

/// What `litert-lm describe` says a model can do.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Info {
    /// The longest conversation it holds, in tokens.
    pub context: Option<u32>,
    pub tools: bool,
    pub thinking: bool,
    pub vision: bool,
    pub audio: bool,
    /// The sampling the model file asks for.
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<u32>,
    /// Whether it brings a drafter for speculative decoding.
    pub drafter: Option<bool>,
}

pub fn parse_info(text: &str) -> Info {
    let value = |name: &str| {
        text.lines()
            .find_map(|l| l.trim().strip_prefix(name)?.strip_prefix(':'))
            .map_or("", str::trim)
    };
    let inputs = value("Input Modalities");
    Info {
        context: value("Max Context Tokens").parse().ok(),
        tools: value("Supports Function Call") == "YES",
        thinking: value("Supports Thinking") == "YES",
        vision: inputs.contains("Vision"),
        audio: inputs.contains("Audio"),
        temperature: value("Sampler Temp").parse().ok(),
        top_p: value("Sampler Top P").parse().ok(),
        top_k: value("Sampler Top K").parse().ok(),
        drafter: match value("Speculative Decoding") {
            "YES" => Some(true),
            "NO" => Some(false),
            _ => None,
        },
    }
}

/// The server's reason, in words that say what to do about it.
pub fn explain(error: &str) -> String {
    // What the runtime says for a build made for another accelerator.
    if ["Signature not found", "not found in the model"]
        .iter()
        .any(|reason| error.contains(reason))
    {
        "This build of the model can't run on this accelerator. Pick another one, or get the matching build in Downloads.".into()
    } else {
        error.lines().next().unwrap_or_default().to_string()
    }
}

/// The newest server log line worth showing while a model loads: access
/// lines say nothing about the load.
pub fn progress_line(log: &str) -> Option<&str> {
    log.lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.contains("HTTP/1."))
}

/// Load `id` on `choice` (or each backend in turn) and return the spec that
/// worked. `attempt` sends one tiny request for a spec.
pub fn load(
    id: &str,
    choice: Option<Backend>,
    runs: &[Backend],
    mut attempt: impl FnMut(&str) -> Result<(), String>,
) -> Result<String, String> {
    let candidates = match choice {
        Some(b) => vec![b],
        None => runs.to_vec(),
    };
    let mut last = String::new();
    for backend in &candidates {
        let spec = format!("{id},{}", backend.id());
        match attempt(&spec) {
            Ok(()) => return Ok(spec),
            Err(e) => last = explain(&e),
        }
    }
    let tried: Vec<&str> = candidates.iter().map(|b| b.label()).collect();
    Err(format!(
        "{id} could not load on {}. {last} (details in Logs)",
        tried.join(", ")
    ))
}

/// Shown while the user waits on what may be an NPU compile.
pub const SLOW_FIRST_RUN: &str =
    "The first run on NPU is slower while the model is prepared. Later runs are fast.";

/// Whether to show [`SLOW_FIRST_RUN`]: a model is loading, or a reply is
/// awaited from an NPU model that has not answered yet (`answered`).
pub fn slow_first_run(loading: bool, waiting: bool, spec: Option<&str>, answered: bool) -> bool {
    let npu = spec.is_some_and(|s| split_spec(s).1 == Some(Backend::Npu));
    loading || (waiting && npu && !answered)
}

const ACTIVE_FILE: &str = "active-model";

pub fn read_active(state_dir: &Path) -> Option<String> {
    std::fs::read_to_string(state_dir.join(ACTIVE_FILE))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Best effort: losing the marker only hides the "Active" card after restart.
pub fn write_active(state_dir: &Path, spec: Option<&str>) {
    let path = state_dir.join(ACTIVE_FILE);
    let _ = match spec {
        Some(spec) => std::fs::write(path, spec),
        None => std::fs::remove_file(path),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_is_summed_up_in_one_line() {
        assert_eq!(details("1 GB", &[Backend::Npu], None), "1 GB · NPU");
        let info = Info {
            context: Some(8192),
            tools: true,
            thinking: true,
            vision: true,
            audio: true,
            ..Info::default()
        };
        assert_eq!(
            details("2 GB", &[Backend::Gpu, Backend::Cpu], Some(&info)),
            "2 GB · 8k context · GPU/CPU · vision · audio · tools · thinking"
        );
    }

    #[test]
    fn a_description_says_what_the_model_can_do() {
        let info = parse_info(
            "[LLM Capabilities]\n  Supports Function Call: YES\n  Supports Thinking:      NO\n  \
             Max Context Tokens:     32768\n  Input Modalities:       Text Audio\n",
        );
        let expected = Info {
            context: Some(32768),
            tools: true,
            thinking: false,
            vision: false,
            audio: true,
            ..Info::default()
        };
        assert_eq!(info, expected);
        let own = parse_info(
            "Sampler Temp: 1.00\nSampler Top K: 64\nSampler Top P: 0.95\nSpeculative Decoding: NO",
        );
        assert_eq!(
            (own.temperature, own.top_k, own.top_p, own.drafter),
            (Some(1.0), Some(64), Some(0.95), Some(false))
        );
        assert_eq!(parse_info("Speculative Decoding: YES").drafter, Some(true));
        assert_eq!(parse_info("ok"), Info::default());
    }

    #[test]
    fn backends_have_their_wire_and_screen_names() {
        assert_eq!(Backend::AUTO.map(Backend::id), ["gpu", "npu", "cpu"]);
        assert_eq!(Backend::AUTO.map(Backend::label), ["GPU", "NPU", "CPU"]);
    }

    #[test]
    fn parses_list_output() {
        let text = "Listing models in: /x\nID      SIZE      MODIFIED\n\
                    gemma4-e2b-32k    3.0 GB    2026-12-20 17:15:02\n";
        let rows = parse_list(text);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "gemma4-e2b-32k");
        assert_eq!(rows[0].size, "3.0 GB");
        assert_eq!(rows[0].modified, "2026-12-20 17:15:02");
        assert!(parse_list("ok").is_empty());
    }

    #[test]
    fn auto_load_stops_at_first_backend_that_works() {
        let mut seen = Vec::new();
        let spec = load("m", None, &Backend::AUTO, |s| {
            seen.push(s.to_string());
            if s.ends_with("npu") {
                Ok(())
            } else {
                Err("no".into())
            }
        });
        assert_eq!(spec.unwrap(), "m,npu");
        assert_eq!(seen, vec!["m,gpu", "m,npu"]);
    }

    #[test]
    fn a_wrong_accelerator_is_explained_and_other_errors_stay_short() {
        let wrong = explain("LiteRtLmError: NOT_FOUND\n? Signature not found: decode");
        assert!(wrong.contains("can't run on this accelerator"), "{wrong}");
        assert_eq!(explain("out of memory\ntrace"), "out of memory");
        assert_eq!(explain(""), "");
        let err = load("m", Some(Backend::Gpu), &Backend::AUTO, |_| {
            Err("Signature not found: decode".into())
        });
        assert!(err.unwrap_err().contains("GPU. This build"));
    }

    #[test]
    fn progress_is_the_last_line_that_is_not_a_request() {
        let log = "Initializing engine\n\n127.0.0.1 - - \"GET /v1/models HTTP/1.1\" 200 -\n\n";
        assert_eq!(progress_line(log), Some("Initializing engine"));
        assert_eq!(progress_line("a\n  b  \n"), Some("b"));
        assert_eq!(progress_line("\n"), None);
    }

    #[test]
    fn a_header_says_what_the_build_runs_on() {
        use Backend::{Cpu, Gpu, Npu};
        let header = |sections: &str| format!("LITERTLM..{sections}").into_bytes();
        assert_eq!(supported(&header("tf_lite_aux")), [Npu]);
        assert_eq!(supported(&header("tf_lite_artisan_text_decoder")), [Gpu]);
        assert_eq!(supported(&header("tf_lite_prefill_decode")), [Gpu, Cpu]);
        assert_eq!(supported(b"tf_lite_aux"), Backend::AUTO);

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("model.litertlm");
        assert_eq!(runs_of(&file), Backend::AUTO);
        let mut bytes = header("tf_lite_aux");
        std::fs::write(&file, &bytes).unwrap();
        assert_eq!(runs_of(&file), [Npu]);
        // The marker may sit anywhere in the header.
        let deep = header(&format!("{}tf_lite_aux", "x".repeat(8_000)));
        std::fs::write(&file, deep).unwrap();
        assert_eq!(runs_of(&file), [Npu]);
        // Only the header is read.
        bytes = header(&"x".repeat(16 * 1024));
        bytes.extend_from_slice(b"tf_lite_aux");
        std::fs::write(&file, &bytes).unwrap();
        assert_eq!(runs_of(&file), [Gpu, Cpu]);
    }

    #[test]
    fn only_working_backends_are_offered_and_requested() {
        let labels = |runs: &[Backend]| -> Vec<_> { choices(runs).iter().map(|c| c.2).collect() };
        assert_eq!(labels(&[Backend::Npu]), ["NPU"]);
        assert_eq!(
            labels(&[Backend::Gpu, Backend::Cpu]),
            ["Auto", "GPU", "CPU"]
        );

        let mut rows = parse_list("ID SIZE MODIFIED\nm 1.0 GB 2026-12-22 10:00:00\n");
        rows[0].runs = &[Backend::Npu];
        let fitted = |spec: &str| fit(spec.into(), &rows);
        assert_eq!(fitted("m"), "m,npu");
        assert_eq!(fitted("m,gpu"), "m,npu");
        assert_eq!(fitted("m,npu"), "m,npu");
        let mut both = rows.clone();
        both[0].runs = &[Backend::Gpu, Backend::Cpu];
        assert_eq!(fit("m,cpu".into(), &both), "m,cpu");
        assert_eq!(fitted("other,gpu"), "other,gpu");
    }

    #[test]
    fn explicit_backend_is_not_retried_elsewhere() {
        let err = load("m", Some(Backend::Cpu), &Backend::AUTO, |_| {
            Err("boom".into())
        })
        .unwrap_err();
        assert!(err.contains("CPU") && err.contains("boom"), "{err}");
        assert_eq!(split_spec("m,cpu"), ("m", Some(Backend::Cpu)));
        assert_eq!(split_spec("m"), ("m", None));
    }

    #[test]
    fn the_slow_start_notice_covers_loading_and_the_first_npu_reply() {
        let npu = Some("m,npu");
        assert!(slow_first_run(true, false, None, false));
        assert!(slow_first_run(false, true, npu, false));
        assert!(!slow_first_run(false, false, npu, false));
        assert!(!slow_first_run(false, true, npu, true));
        assert!(!slow_first_run(false, true, Some("m,gpu"), false));
        assert!(!slow_first_run(false, true, None, false));
    }

    #[test]
    fn active_marker_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_active(dir.path()), None);
        write_active(dir.path(), Some("m,npu"));
        assert_eq!(read_active(dir.path()).as_deref(), Some("m,npu"));
        write_active(dir.path(), None);
        assert_eq!(read_active(dir.path()), None);
    }
}
