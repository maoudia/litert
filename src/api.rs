use serde::Serialize;
use serde_json::Value;

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: Vec<Message<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
}

#[derive(Serialize)]
struct Message<'a> {
    role: &'a str,
    content: &'a str,
}

/// POST /v1/chat/completions and return the assistant reply.
pub fn chat(
    host: &str,
    port: u16,
    model: &str,
    prompt: &str,
    system: Option<&str>,
    max_tokens: Option<u32>,
) -> Result<String, String> {
    let mut messages = Vec::new();
    if let Some(system) = system {
        messages.push(Message {
            role: "system",
            content: system,
        });
    }
    messages.push(Message {
        role: "user",
        content: prompt,
    });

    let url = format!("http://{host}:{port}/v1/chat/completions");
    let body = ureq::post(&url)
        .send_json(&ChatRequest {
            model,
            messages,
            max_tokens,
        })
        .map_err(|e| format!("{e} (is the server running? try: litert-cli start)"))?
        .body_mut()
        .read_json::<Value>()
        .map_err(|e| format!("unreadable response: {e}"))?;

    body.pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(String::from)
        .ok_or_else(|| format!("no content in response: {body}"))
}

/// GET /v1/models; returns model ids/names.
pub fn models(host: &str, port: u16) -> Result<Vec<String>, String> {
    let url = format!("http://{host}:{port}/v1/models");
    let body = ureq::get(&url)
        .call()
        .map_err(|e| format!("{e} (is the server running?)"))?
        .body_mut()
        .read_json::<Value>()
        .map_err(|e| format!("unreadable response: {e}"))?;
    let ids = body
        .get("data")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|m| m.get("id").and_then(Value::as_str).map(String::from))
                .collect()
        })
        .unwrap_or_default();
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chat_request_serializes_openai_shape() {
        let req = ChatRequest {
            model: "m.litertlm",
            messages: vec![Message {
                role: "user",
                content: "Hi",
            }],
            max_tokens: None,
        };
        let value = serde_json::to_value(&req).unwrap();
        assert_eq!(value["model"], "m.litertlm");
        assert_eq!(value["messages"][0]["role"], "user");
        assert_eq!(value["messages"][0]["content"], "Hi");
        assert!(value.get("max_tokens").is_none());
    }

    #[test]
    fn extracts_reply_from_openai_response() {
        let body = json!({"choices": [{"message": {"role": "assistant", "content": "Hello!"}}]});
        assert_eq!(
            body.pointer("/choices/0/message/content")
                .and_then(Value::as_str),
            Some("Hello!")
        );
    }

    #[test]
    fn extracts_model_ids() {
        let body = json!({"data": [{"id": "a.litertlm"}, {"id": "b.litertlm"}]});
        let ids: Vec<String> = body
            .get("data")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|m| m.get("id").and_then(Value::as_str).map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(ids, vec!["a.litertlm", "b.litertlm"]);
    }
}
