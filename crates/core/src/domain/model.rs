//! Model-resolution domain logic: which model a request targets and how the
//! backend hint reaches the server. UI-agnostic; lives in the core later.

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
