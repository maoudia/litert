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
    let root = base_url.trim_end_matches("/v1");
    let zed = serde_json::json!({"language_models": {"openai_compatible": {"lmkit": {
        "api_url": base_url,
        "available_models": [{"name": spec, "display_name": spec, "max_tokens": 32768}],
    }}}});
    vec![
        Integration {
            name: "OpenCode",
            icon: "opencode",
            note: "Copy writes a separate config (skills off); your own stays untouched.",
            command: Some(format!(
                "OPENCODE_CONFIG={} opencode --standalone -m {}",
                quote(&config.display().to_string()),
                quote(&format!("lmkit/{spec}")),
            )),
        },
        Integration {
            name: "Codex",
            icon: "codex",
            note: "Uses the Responses API. Flags only, no config change.",
            command: Some(format!(
                "codex -c model_provider=lmkit -c model_providers.lmkit.name=LMKit \
                 -c model_providers.lmkit.base_url={base_url} \
                 -c model_providers.lmkit.wire_api=responses -m {}",
                quote(spec),
            )),
        },
        Integration {
            name: "Aider",
            icon: "terminal",
            note: "Pair programming in your repository. Run it in the project's folder.",
            command: Some(format!(
                "OPENAI_API_BASE={base_url} OPENAI_API_KEY=lmkit aider --model {}",
                quote(&format!("openai/{spec}")),
            )),
        },
        Integration {
            name: "goose",
            icon: "goose",
            note: "It needs a model that can call tools.",
            command: Some(format!(
                "GOOSE_PROVIDER=openai OPENAI_HOST={root} OPENAI_API_KEY=lmkit GOOSE_MODEL={} \
                 goose session",
                quote(spec),
            )),
        },
        Integration {
            name: "Cline",
            icon: "cline",
            note: "In its settings, choose the provider \"OpenAI Compatible\" and enter these.",
            command: Some(format!(
                "Base URL: {base_url}\nAPI Key: lmkit\nModel ID: {spec}"
            )),
        },
        Integration {
            name: "Zed",
            icon: "zed",
            note: "Add to settings.json. Zed then asks for a key: any text will do.",
            command: Some(format!("{zed:#}")),
        },
        Integration {
            name: "Open WebUI",
            icon: "openwebui",
            note: "A chat page in the browser, at http://localhost:8080. Needs uv.",
            command: Some(format!(
                "OPENAI_API_BASE_URL={base_url} OPENAI_API_KEY=lmkit \
                 DATA_DIR=~/.open-webui uvx --python 3.12 open-webui@latest serve"
            )),
        },
        Integration {
            name: "LangChain",
            icon: "langchain",
            note: "Python, with the langchain-openai package.",
            command: Some(format!(
                "from langchain_openai import ChatOpenAI\n\n\
                 llm = ChatOpenAI(model={}, base_url={}, api_key=\"lmkit\")",
                serde_json::json!(spec),
                serde_json::json!(base_url),
            )),
        },
        Integration {
            name: "OpenAI SDKs",
            icon: "openai",
            note: "Any client that reads the standard variables. The key is ignored.",
            command: Some(format!(
                "export OPENAI_BASE_URL={base_url}\nexport OPENAI_API_KEY=lmkit\nexport OPENAI_MODEL={}",
                quote(spec),
            )),
        },
        Integration {
            name: "curl",
            icon: "curl",
            note: "A quick check that the server answers.",
            command: Some(format!(
                "curl {base_url}/chat/completions -H 'Content-Type: application/json' -d {}",
                quote(&body.to_string()),
            )),
        },
        Integration {
            name: "Claude Code",
            icon: "claude",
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
        assert!(command("Aider").ends_with("--model 'openai/m,npu'"));
        // goose adds the path itself.
        assert!(command("goose").contains("OPENAI_HOST=http://h:1 "));
        let zed: serde_json::Value = serde_json::from_str(&command("Zed")).unwrap();
        let provider = &zed["language_models"]["openai_compatible"]["lmkit"];
        assert_eq!(provider["api_url"], "http://h:1/v1");
        assert!(command("LangChain").contains("model=\"m,npu\", base_url=\"http://h:1/v1\""));
        let config: serde_json::Value =
            serde_json::from_str(&opencode_config("http://h:1/v1", "m,npu")).unwrap();
        assert!(config["provider"]["lmkit"]["models"]["m,npu"].is_object());
    }
}
