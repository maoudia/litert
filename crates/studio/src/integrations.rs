//! How to point other tools at the local server. Pure text generation.

use std::path::Path;

pub struct Integration {
    pub name: &'static str,
    pub icon: &'static str,
    pub note: &'static str,
    /// `None` when the tool cannot talk to this server.
    pub command: Option<String>,
}

/// Config that registers this server in OpenCode without touching the user's.
pub fn opencode_config(base_url: &str, spec: &str) -> String {
    let config = serde_json::json!({
        "$schema": "https://opencode.ai/config.json",
        "provider": {"lmkit": {
            "npm": "@ai-sdk/openai-compatible",
            "name": "LMKit",
            "options": {"baseURL": base_url},
            "models": {spec: {"name": spec, "limit": {"context": 32768, "output": 4096}}},
        }},
        // A small local model loops on the agent skills of the user's setup.
        "permission": {"skill": "deny"},
    });
    format!("{config:#}\n")
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

pub fn all(base_url: &str, spec: &str, state_dir: &Path) -> Vec<Integration> {
    let config = state_dir.join("opencode.json");
    let body = serde_json::json!({
        "model": spec,
        "messages": [{"role": "user", "content": "Hello"}],
    });
    vec![
        Integration {
            name: "OpenCode",
            icon: "code",
            note: "Copy writes a separate config (skills off); your own stays untouched.",
            command: Some(format!(
                "OPENCODE_CONFIG={} opencode --standalone -m {}",
                quote(&config.display().to_string()),
                quote(&format!("lmkit/{spec}")),
            )),
        },
        Integration {
            name: "Codex",
            icon: "terminal",
            note: "Uses the Responses API. Flags only, no config change.",
            command: Some(format!(
                "codex -c model_provider=lmkit -c model_providers.lmkit.name=LMKit \
                 -c model_providers.lmkit.base_url={base_url} \
                 -c model_providers.lmkit.wire_api=responses -m {}",
                quote(spec),
            )),
        },
        Integration {
            name: "OpenAI SDKs",
            icon: "braces",
            note: "Any client that reads the standard variables. The key is ignored.",
            command: Some(format!(
                "export OPENAI_BASE_URL={base_url}\nexport OPENAI_API_KEY=lmkit\nexport OPENAI_MODEL={}",
                quote(spec),
            )),
        },
        Integration {
            name: "curl",
            icon: "link",
            note: "A quick check that the server answers.",
            command: Some(format!(
                "curl {base_url}/chat/completions -H 'Content-Type: application/json' -d {}",
                quote(&body.to_string()),
            )),
        },
        Integration {
            name: "Claude Code",
            icon: "asterisk",
            note: "Not supported: it needs the Anthropic API, which litert-lm does not serve.",
            command: None,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_carry_the_model_and_quote_it() {
        let list = all("http://h:1/v1", "m,npu", Path::new("/s t"));
        let command = |name: &str| {
            let i = list.iter().find(|i| i.name == name).unwrap();
            i.command.clone().unwrap_or_default()
        };
        // The separator is the platform's.
        let config = Path::new("/s t").join("opencode.json");
        let expected = format!("OPENCODE_CONFIG='{}'", config.display());
        assert!(command("OpenCode").starts_with(&expected));
        assert!(command("OpenCode").ends_with("-m 'lmkit/m,npu'"));
        assert!(command("Codex").contains("wire_api=responses"));
        assert!(command("Claude Code").is_empty());
        let config: serde_json::Value =
            serde_json::from_str(&opencode_config("http://h:1/v1", "m,npu")).unwrap();
        assert!(config["provider"]["lmkit"]["models"]["m,npu"].is_object());
    }
}
