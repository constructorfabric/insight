use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::ChatError;
use super::conversation::ModelTransport;
use super::tools::{ANSWER_TOOL, CREATE_TOOL, LOOK_UP_TOOL, proposal_tools};
use crate::v3::domain::access::TenantId;
use crate::v3::host::{AiCallError, AiModel};

const CHAT_MAX_TOKENS: u32 = 2048;

pub(super) struct HostModel<'a> {
    model: &'a dyn AiModel,
    tenant: TenantId,
}

impl<'a> HostModel<'a> {
    pub(super) fn new(model: &'a dyn AiModel, tenant: TenantId) -> Self {
        Self { model, tenant }
    }
}

impl std::fmt::Debug for HostModel<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HostModel")
            .field("tenant", &self.tenant)
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl ModelTransport for HostModel<'_> {
    async fn send(
        &self,
        system: &str,
        messages: &[Message],
    ) -> Result<MessagesResponse, ChatError> {
        let request = MessagesRequest {
            max_tokens: CHAT_MAX_TOKENS,
            system,
            messages,
            tools: proposal_tools(),
            tool_choice: json!({ "type": "any" }),
        };
        let body = serde_json::to_value(&request).map_err(|error| {
            tracing::error!(%error, "The model request did not serialize.");
            ChatError::Failed
        })?;

        let answer = self
            .model
            .messages(self.tenant.uuid(), body)
            .await
            .map_err(|error| call_error(&error))?;

        serde_json::from_value(answer).map_err(|error| {
            tracing::error!(%error, "The model answer did not parse.");
            ChatError::Failed
        })
    }
}

fn call_error(error: &AiCallError) -> ChatError {
    match error {
        AiCallError::Disabled => ChatError::Disabled,
        AiCallError::NoKey => ChatError::NoKey,
        AiCallError::Busy => ChatError::Busy,
        AiCallError::TokenRejected => ChatError::TokenRejected,
        AiCallError::Unavailable => ChatError::Unavailable,
        AiCallError::Timeout => ChatError::Timeout,
        AiCallError::Failed => ChatError::Failed,
    }
}

#[derive(Debug, Serialize)]
struct MessagesRequest<'a> {
    max_tokens: u32,
    system: &'a str,
    messages: &'a [Message],
    tools: Vec<Value>,
    tool_choice: Value,
}

/// One turn on the wire. `content` is a string for prose and an array of
/// content blocks when it carries a tool result, which is why it is a value
/// rather than a `&str`.
#[derive(Debug, Clone, Serialize)]
pub(super) struct Message {
    pub(super) role: &'static str,
    pub(super) content: Value,
}

impl Message {
    pub(super) fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user",
            content: Value::String(content.into()),
        }
    }

    pub(super) fn said(content: impl Into<String>) -> Self {
        Self {
            role: "assistant",
            content: Value::String(content.into()),
        }
    }

    /// INVARIANT: the `tool_use` block it produced must precede the result we
    /// return for it.
    pub(super) fn assistant(blocks: Value) -> Self {
        Self {
            role: "assistant",
            content: blocks,
        }
    }

    pub(super) fn tool_result(id: &str, content: &str) -> Self {
        Self {
            role: "user",
            content: json!([{
                "type": "tool_result",
                "tool_use_id": id,
                "content": content,
            }]),
        }
    }

    pub(super) fn tool_error(id: &str, content: &str) -> Self {
        Self {
            role: "user",
            content: json!([{
                "type": "tool_result",
                "tool_use_id": id,
                "is_error": true,
                "content": content,
            }]),
        }
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct MessagesResponse {
    #[serde(default)]
    content: Vec<ContentBlock>,
}

impl MessagesResponse {
    pub(super) fn blocks(&self) -> Value {
        Value::Array(
            self.content
                .iter()
                .map(|block| {
                    if block.kind == "tool_use" {
                        json!({
                            "type": "tool_use",
                            "id": block.id,
                            "name": block.name,
                            "input": block.input.clone().unwrap_or(json!({})),
                        })
                    } else {
                        json!({ "type": "text", "text": block.text })
                    }
                })
                .collect(),
        )
    }

    pub(super) fn terminal_tool_id(&self) -> Option<&str> {
        self.content
            .iter()
            .find(|block| {
                block.kind == "tool_use" && (block.name == ANSWER_TOOL || block.name == CREATE_TOOL)
            })
            .map(|block| block.id.as_str())
    }

    pub(super) fn look_up(&self) -> Option<LookUp> {
        let block = self
            .content
            .iter()
            .find(|block| block.kind == "tool_use" && block.name == LOOK_UP_TOOL)?;
        let tables = block
            .input
            .as_ref()?
            .get("datasets")?
            .as_array()?
            .iter()
            .filter_map(|name| name.as_str().map(str::to_owned))
            .collect::<Vec<_>>();

        (!tables.is_empty()).then_some(LookUp {
            id: block.id.clone(),
            tables,
        })
    }

    fn text(&self) -> String {
        self.content
            .iter()
            .filter(|block| block.kind == "text")
            .map(|block| block.text.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub(super) fn proposal_json(&self) -> String {
        for block in &self.content {
            if block.kind != "tool_use" {
                continue;
            }
            let intent = match block.name.as_str() {
                ANSWER_TOOL => "answer",
                CREATE_TOOL => "create",
                _ => continue,
            };
            if let Some(Value::Object(fields)) = block.input.clone() {
                let mut tagged = fields;
                tagged.insert("intent".to_owned(), Value::String(intent.to_owned()));
                return Value::Object(tagged).to_string();
            }
        }

        self.text()
    }
}

#[derive(Debug)]
pub(super) struct LookUp {
    id: String,
    tables: Vec<String>,
}

impl LookUp {
    pub(super) fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn tables(&self) -> &[String] {
        &self.tables
    }
}

#[derive(Debug, Deserialize)]
struct ContentBlock {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    input: Option<Value>,
}
