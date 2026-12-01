use std::path::PathBuf;

use anyhow::Result;
use async_trait::async_trait;
use futures::stream;
use oi_kit_provider_types::{
    base::{MessageStream, Provider},
    conversation::{
        message::Message,
        token_usage::{ProviderUsage, Usage},
    },
    errors::ProviderError,
    formats::openai,
    images::ImageFormat,
    model::ModelConfig,
};
use rmcp::model::{CallToolRequestParams, Tool};
use serde_json::{json, Value};

use crate::eredu_engine::Engine;

pub struct EreduProvider {
    pub model_path: String,
    engine: Engine,
}

impl EreduProvider {
    pub async fn load(model_path: &str) -> Result<Self> {
        let engine = Engine::load(PathBuf::from(model_path)).await?;
        Ok(Self {
            model_path: model_path.to_owned(),
            engine,
        })
    }
}

// oi-kit's OpenAI formatter preserves the tool request/response IDs. The local
// text template expects plain text and decoded JSON objects for tool arguments.
fn template_messages(system: &str, messages: &[Message]) -> Result<Vec<Value>, ProviderError> {
    let mut result = Vec::new();
    if !system.is_empty() {
        result.push(json!({ "role": "system", "content": system }));
    }
    let visible = messages
        .iter()
        .filter(|m| m.is_agent_visible())
        .cloned()
        .collect::<Vec<_>>();
    for mut message in openai::format_messages(&visible, &ImageFormat::OpenAi) {
        if let Some(parts) = message["content"].as_array() {
            let text = parts
                .iter()
                .map(|part| {
                    part["text"].as_str().ok_or_else(|| {
                        ProviderError::ExecutionError("Eredu review expects text input".into())
                    })
                })
                .collect::<Result<Vec<_>, _>>()?
                .join("\n");
            message["content"] = Value::String(text);
        }
        if let Some(calls) = message.get_mut("tool_calls").and_then(Value::as_array_mut) {
            for call in calls {
                if let Some(arguments) = call["function"]["arguments"].as_str() {
                    call["function"]["arguments"] =
                        serde_json::from_str(arguments).map_err(|e| {
                            ProviderError::ExecutionError(format!(
                                "invalid tool arguments in history: {e}"
                            ))
                        })?;
                }
            }
        }
        result.push(message);
    }
    Ok(result)
}

#[async_trait]
impl Provider for EreduProvider {
    fn get_name(&self) -> &str {
        "eredu"
    }

    async fn stream(
        &self,
        model: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<MessageStream, ProviderError> {
        let messages = template_messages(system, messages)?;
        let declarations = tools
            .iter()
            .map(|tool| {
                let mut function = json!({"name": tool.name, "parameters": tool.input_schema});
                if let Some(description) = &tool.description {
                    function["description"] = json!(description);
                }
                json!({"type": "function", "function": function})
            })
            .collect();
        let limit = usize::try_from(model.max_tokens.unwrap_or(2048))
            .map_err(|_| ProviderError::ExecutionError("invalid output token limit".into()))?;
        let result = self
            .engine
            .generate(messages, declarations, limit)
            .await
            .map_err(|e| {
                ProviderError::ExecutionError(format!("Eredu generation failed: {e:#}"))
            })?;

        let mut message = Message::assistant().with_generated_id();
        if !result.text.is_empty() {
            message = message.with_text(result.text);
        }
        for call in result.calls {
            let params = CallToolRequestParams::new(call.name).with_arguments(call.arguments);
            message = message.with_tool_request(call.id, Ok(params));
        }
        let usage = Usage::new(
            Some(result.input_tokens as i64),
            Some(result.output_tokens as i64),
            None,
        );
        let usage = ProviderUsage::new(model.model_name.clone(), usage);
        Ok(Box::pin(stream::once(async move {
            Ok((Some(message), Some(usage)))
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::{CallToolResult, ContentBlock};

    #[test]
    fn read_result_reaches_the_template_with_its_call_id_and_exact_text() {
        let call_id = "read-7c91";
        let contents = "review-31fd74a9\nquoted: \"café\"\n";
        let call = CallToolRequestParams::new("read").with_arguments(
            [("path".to_owned(), json!("value.txt"))]
                .into_iter()
                .collect(),
        );
        let history = [
            Message::user().with_text("Read value.txt."),
            Message::assistant().with_tool_request(call_id, Ok(call)),
            Message::user().with_tool_response(
                call_id,
                Ok(CallToolResult::success(vec![ContentBlock::text(contents)])),
            ),
        ];

        let wire = template_messages("Use the file tool.", &history).unwrap();
        assert_eq!(wire.len(), 4);
        assert_eq!(
            wire[0],
            json!({"role":"system","content":"Use the file tool."})
        );
        assert_eq!(wire[1], json!({"role":"user","content":"Read value.txt."}));
        assert_eq!(wire[2]["role"], "assistant");
        assert_eq!(
            wire[2]["tool_calls"],
            json!([{
                "id":call_id, "type":"function",
                "function":{"name":"read","arguments":{"path":"value.txt"}}
            }])
        );
        assert_eq!(
            wire[3],
            json!({"role":"tool","tool_call_id":call_id,"content":contents})
        );
    }
}
