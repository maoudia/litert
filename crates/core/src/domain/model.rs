//! Model-resolution domain logic: which model a request targets and how the
//! backend hint reaches the server. UI-agnostic; lives in the core.

use crate::openai;

/// Flag > `$LITERT_LM_MODEL` > config.toml > the single registered model.
pub fn resolve_model(
    explicit: Option<&str>,
    from_env: Option<&str>,
    from_config: Option<&str>,
    host: &str,
    port: u16,
) -> Result<String, String> {
    if let Some(m) = explicit.or(from_env).or(from_config) {
        return Ok(m.to_string());
    }
    let ids = openai::models(host, port)?;
    match pick_single(&ids) {
        Some(m) => Ok(m.to_string()),
        None if ids.is_empty() => Err("no model: nothing registered yet; import one with: \
             lmkit model import --from-huggingface-repo \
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

pub fn pick_single(ids: &[String]) -> Option<&str> {
    match ids {
        [one] => Some(one),
        _ => None,
    }
}

/// Append the backend hint the way the server expects: `model,backend`.
pub fn with_backend(model: &str, backend: Option<&str>) -> String {
    if let Some(b) = backend.filter(|b| !b.is_empty()) {
        format!("{model},{b}")
    } else {
        model.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_io::spawn_json_server;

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

    #[test]
    fn resolve_model_prefers_explicit_then_env_then_config() {
        // No server: the short-circuit must answer before any lookup, so a
        // body-swapping mutant (Ok("xyzzy") / Ok("")) fails on the value.
        assert_eq!(
            resolve_model(Some("flag"), Some("env"), Some("cfg"), "h", 1).unwrap(),
            "flag"
        );
        assert_eq!(
            resolve_model(None, Some("env"), Some("cfg"), "h", 1).unwrap(),
            "env"
        );
        assert_eq!(
            resolve_model(None, None, Some("cfg"), "h", 1).unwrap(),
            "cfg"
        );
    }

    #[test]
    fn resolve_model_discovers_a_single_registered_model() {
        let (port, handle) = spawn_json_server(r#"{"data":[{"id":"only.litertlm"}]}"#.to_string());
        assert_eq!(
            resolve_model(None, None, None, "127.0.0.1", port).unwrap(),
            "only.litertlm"
        );
        handle.join().unwrap();
    }

    #[test]
    fn resolve_model_errors_when_nothing_is_registered() {
        let (port, handle) = spawn_json_server(r#"{"data":[]}"#.to_string());
        let err = resolve_model(None, None, None, "127.0.0.1", port).unwrap_err();
        assert!(err.contains("nothing registered yet"), "{err}");
        handle.join().unwrap();
    }

    #[test]
    fn resolve_model_errors_when_several_models_are_registered() {
        let (port, handle) = spawn_json_server(r#"{"data":[{"id":"a"},{"id":"b"}]}"#.to_string());
        let err = resolve_model(None, None, None, "127.0.0.1", port).unwrap_err();
        assert!(err.contains("2 registered (a, b)"), "{err}");
        handle.join().unwrap();
    }
}
