//! Per-model parameters in `litert-lm`'s own `config.json`. The server reads
//! engine settings from it when it starts; it ignores the sampling ones, so
//! the app sends those with each message.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::engine::Info;

/// What a parameter accepts. The server refuses to start on a config outside
/// its schema, so nothing else is ever written.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Accepts {
    /// A whole number of at least this.
    Whole(i64),
    /// A number from zero to this.
    Upto(f64),
    /// One of these words.
    Word(&'static [&'static str]),
}

pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub accepts: Accepts,
    /// Only takes effect when the server starts again.
    pub restart: bool,
}

impl Field {
    /// The words to choose from; none for a number.
    pub fn words(&self) -> &'static [&'static str] {
        match self.accepts {
            Accepts::Word(words) => words,
            Accepts::Whole(_) | Accepts::Upto(_) => &[],
        }
    }
}

const fn field(key: &'static str, label: &'static str, accepts: Accepts, restart: bool) -> Field {
    Field {
        key,
        label,
        accepts,
        restart,
    }
}

pub const NUMBERS: [Field; 7] = [
    field("temperature", "Temperature", Accepts::Upto(2.), false),
    field("top_p", "Top-p", Accepts::Upto(1.), false),
    field("top_k", "Top-k", Accepts::Whole(1), false),
    field(
        "max_output_tokens",
        "Longest answer (tokens)",
        Accepts::Whole(1),
        false,
    ),
    field(
        "max_num_tokens",
        "Context window (tokens)",
        Accepts::Whole(1),
        true,
    ),
    field(
        "thinking_budget",
        "Thinking budget (tokens)",
        Accepts::Whole(1),
        true,
    ),
    field("cpu_thread_count", "CPU threads", Accepts::Whole(1), true),
];

pub const WORDS: [Field; 2] = [
    field(
        "speculative_decoding",
        "Speculative decoding",
        Accepts::Word(&["on", "off"]),
        true,
    ),
    field(
        "kv_cache_type",
        "KV cache",
        Accepts::Word(&["default", "int8"]),
        true,
    ),
];

impl Field {
    /// The value to store for what was typed; `None` removes the setting.
    pub fn parse(&self, typed: &str) -> Result<Option<Value>, String> {
        let typed = typed.trim();
        if typed.is_empty() {
            return Ok(None);
        }
        let value = match self.accepts {
            Accepts::Whole(min) => typed
                .parse::<i64>()
                .ok()
                .filter(|n| *n >= min && *n <= i64::from(i32::MAX))
                .map(Value::from),
            Accepts::Upto(max) => typed
                .parse::<f64>()
                .ok()
                .filter(|n| (0. ..=max).contains(n))
                .map(Value::from),
            Accepts::Word(words) => words.contains(&typed).then(|| Value::from(typed)),
        };
        value.map(Some).ok_or_else(|| match self.accepts {
            Accepts::Whole(min) => format!("{}: a whole number from {min}", self.label),
            Accepts::Upto(max) => format!("{}: a number from 0 to {max}", self.label),
            Accepts::Word(words) => format!("{}: one of {}", self.label, words.join(", ")),
        })
    }
}

pub fn file(cli_base: &Path) -> PathBuf {
    cli_base.join("config.json")
}

/// The whole file; no file is an empty one. A file that is not a JSON object
/// is an error, so that saving never replaces what it could not read.
fn read(cli_base: &Path) -> Result<Map<String, Value>, String> {
    let path = file(cli_base);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    serde_json::from_str(&text).map_err(|e| format!("{} is not valid: {e}", path.display()))
}

/// What is set for model `id`.
pub fn load(cli_base: &Path, id: &str) -> Result<Map<String, Value>, String> {
    let all = read(cli_base)?;
    Ok(all
        .get("models")
        .and_then(|models| models.get(id))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default())
}

/// What every model without its own value gets: the file's `default` section.
pub fn defaults(cli_base: &Path) -> Map<String, Value> {
    read(cli_base)
        .ok()
        .and_then(|mut all| match all.remove("default") {
            Some(Value::Object(defaults)) => Some(defaults),
            _ => None,
        })
        .unwrap_or_default()
}

/// What a parameter is when nothing is saved for the model: the file's
/// `default` section, else what the model or the server does on its own.
pub fn unset(field: &Field, shared: &Map<String, Value>, info: Option<&Info>) -> String {
    if let Some(value) = shared.get(field.key) {
        let value = value.as_str().map_or(value.to_string(), str::to_lowercase);
        return format!("{value} (config.json)");
    }
    let own = info.and_then(|info| match field.key {
        "temperature" => info.temperature.map(|n| n.to_string()),
        "top_p" => info.top_p.map(|n| n.to_string()),
        "top_k" => info.top_k.map(|n| n.to_string()),
        "max_num_tokens" => info.context.map(|n| n.to_string()),
        _ => None,
    });
    match (own, field.key) {
        (Some(value), _) => format!("{value} (model)"),
        (None, "max_output_tokens" | "thinking_budget") => "no limit".into(),
        (None, "cpu_thread_count") => "automatic".into(),
        _ => "default".into(),
    }
}

/// Set (or, with `None`, remove) `changes` for model `id`, keeping the rest of
/// the file.
pub fn save(cli_base: &Path, id: &str, changes: &[(&str, Option<Value>)]) -> Result<(), String> {
    let mut all = read(cli_base)?;
    let mut models = match all.remove("models") {
        Some(Value::Object(models)) => models,
        None => Map::new(),
        Some(_) => return Err("config.json: \"models\" is not an object".into()),
    };
    let mut model = match models.remove(id) {
        Some(Value::Object(model)) => model,
        _ => Map::new(),
    };
    for (key, value) in changes {
        match value {
            Some(value) => model.insert((*key).to_string(), value.clone()),
            None => model.remove(*key),
        };
    }
    if !model.is_empty() {
        models.insert(id.to_string(), Value::Object(model));
    }
    all.insert("models".into(), Value::Object(models));
    let text = format!("{:#}\n", Value::Object(all));
    let path = file(cli_base);
    let temp = path.with_extension("json.tmp");
    std::fs::create_dir_all(cli_base)
        .and_then(|()| std::fs::write(&temp, text))
        .and_then(|()| std::fs::rename(&temp, &path))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// The settings that travel with a message.
pub fn sampling(model: &Map<String, Value>) -> Map<String, Value> {
    [
        ("temperature", "temperature"),
        ("top_p", "top_p"),
        ("top_k", "top_k"),
        ("seed", "seed"),
        ("max_output_tokens", "max_completion_tokens"),
    ]
    .into_iter()
    .filter_map(|(set, sent)| Some((sent.to_string(), model.get(set)?.clone())))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_empty_field_names_the_shared_value_first() {
        let dir = tempfile::tempdir().unwrap();
        assert!(defaults(dir.path()).is_empty());
        std::fs::write(
            file(dir.path()),
            r#"{"default":{"temperature":0.2,"kv_cache_type":"INT8"}}"#,
        )
        .unwrap();
        let shared = defaults(dir.path());
        assert_eq!(unset(&NUMBERS[0], &shared, None), "0.2 (config.json)");
        assert_eq!(unset(&WORDS[1], &shared, None), "int8 (config.json)");
        let info = crate::engine::parse_info("Sampler Temp: 1.00\nSampler Top P: 0.95");
        assert_eq!(unset(&NUMBERS[0], &Map::new(), Some(&info)), "1 (model)");
        assert_eq!(unset(&NUMBERS[1], &shared, Some(&info)), "0.95 (model)");
        assert_eq!(unset(&NUMBERS[2], &shared, Some(&info)), "default");
    }

    #[test]
    fn saving_changes_one_model_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("cli");
        assert!(load(&base, "a").unwrap().is_empty());
        save(&base, "a", &[("top_k", Some(json!(5)))]).unwrap();
        std::fs::write(
            file(&base),
            r#"{"default":{"backend":"gpu"},"mine":1,"models":{"a":{"cache":"no"},"b":{"top_k":2}}}"#,
        )
        .unwrap();
        save(&base, "a", &[("top_p", Some(json!(0.5))), ("cache", None)]).unwrap();
        let all: Value =
            serde_json::from_str(&std::fs::read_to_string(file(&base)).unwrap()).unwrap();
        assert_eq!(
            all,
            json!({"default":{"backend":"gpu"},"mine":1,"models":{"a":{"top_p":0.5},"b":{"top_k":2}}})
        );
        // A model with nothing set leaves the file.
        save(&base, "a", &[("top_p", None)]).unwrap();
        assert!(load(&base, "a").unwrap().is_empty());
        assert_eq!(load(&base, "b").unwrap()["top_k"], 2);
    }

    #[test]
    fn a_file_that_cannot_be_understood_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        for broken in ["{oops", "[1]", r#"{"models":3}"#] {
            std::fs::write(file(base), broken).unwrap();
            assert!(save(base, "a", &[]).is_err(), "{broken}");
            assert_eq!(std::fs::read_to_string(file(base)).unwrap(), broken);
        }
        std::fs::write(file(base), "  ").unwrap();
        assert!(load(base, "a").unwrap().is_empty());
        std::fs::remove_file(file(base)).unwrap();
        std::fs::create_dir(file(base)).unwrap();
        assert!(load(base, "a").unwrap_err().contains("cannot read"));
        std::fs::remove_dir(file(base)).unwrap();
        std::fs::create_dir(base.join("config.json.tmp")).unwrap();
        assert!(save(base, "a", &[]).unwrap_err().contains("cannot write"));
    }

    #[test]
    fn only_values_the_server_accepts_are_taken() {
        let of = |key: &str| NUMBERS.iter().chain(&WORDS).find(|f| f.key == key).unwrap();
        assert_eq!(of("top_k").parse(" 4 "), Ok(Some(json!(4))));
        assert_eq!(of("top_k").parse(""), Ok(None));
        for bad in ["0", "-1", "1.5", "x", "9999999999"] {
            assert!(of("top_k").parse(bad).is_err(), "{bad}");
        }
        assert_eq!(of("temperature").parse("2"), Ok(Some(json!(2.0))));
        for bad in ["2.1", "-0.1", "NaN"] {
            assert!(of("temperature").parse(bad).is_err(), "{bad}");
        }
        assert_eq!(of("kv_cache_type").parse("int8"), Ok(Some(json!("int8"))));
        assert!(of("kv_cache_type").parse("x").unwrap_err().contains("int8"));
    }

    #[test]
    fn sampling_is_what_the_request_carries() {
        let model = json!({"temperature":0.2,"max_output_tokens":9,"max_num_tokens":100});
        let sent = sampling(model.as_object().unwrap());
        assert_eq!(
            Value::Object(sent),
            json!({"temperature":0.2,"max_completion_tokens":9})
        );
    }

    #[test]
    fn a_field_keeps_what_it_is_given() {
        let made = field("k", "K", Accepts::Word(&["a"]), true);
        assert_eq!((made.key, made.label, made.restart), ("k", "K", true));
        assert_eq!(made.words(), ["a"]);
        assert!(NUMBERS[0].words().is_empty() && NUMBERS[2].words().is_empty());
    }

    #[test]
    fn saving_one_key_keeps_the_others_of_that_model() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), "m", &[("top_k", Some(serde_json::json!(3)))]).unwrap();
        save(dir.path(), "m", &[("top_p", Some(serde_json::json!(0.5)))]).unwrap();
        let kept = load(dir.path(), "m").unwrap();
        assert_eq!(kept.len(), 2, "{kept:?}");
    }
}
