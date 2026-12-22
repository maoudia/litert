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
            })
        })
        .collect()
}

/// Load `id` on `choice` (or each backend in turn) and return the spec that
/// worked. `attempt` sends one tiny request for a spec.
pub fn load(
    id: &str,
    choice: Option<Backend>,
    mut attempt: impl FnMut(&str) -> Result<(), String>,
) -> Result<String, String> {
    let candidates = match choice {
        Some(b) => vec![b],
        None => Backend::AUTO.to_vec(),
    };
    let mut last = String::new();
    for backend in &candidates {
        let spec = format!("{id},{}", backend.id());
        match attempt(&spec) {
            Ok(()) => return Ok(spec),
            Err(e) => last = e,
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
        let spec = load("m", None, |s| {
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
    fn explicit_backend_is_not_retried_elsewhere() {
        let err = load("m", Some(Backend::Cpu), |_| Err("boom".into())).unwrap_err();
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
