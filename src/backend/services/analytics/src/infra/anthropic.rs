use std::time::Duration;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

const ANTHROPIC_VERSION: &str = "2023-06-01";
const LOGGED_ERROR_MESSAGE_CHARS: usize = 400;

#[derive(Debug, thiserror::Error)]
pub enum AnthropicError {
    #[error("the key was rejected upstream")]
    TokenRejected,
    #[error("the model is unavailable right now")]
    Unavailable,
    #[error("the model did not answer in time")]
    Timeout,
    #[error("the model call failed")]
    Failed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u32,
    pub output_tokens: u32,
}

#[derive(Debug, Clone)]
pub struct Answer {
    pub text: String,
    pub usage: Usage,
}

#[derive(Debug, Clone)]
pub struct AnthropicClient {
    http: reqwest::Client,
    api_base: String,
}

impl AnthropicClient {
    pub fn new(api_base: &str, timeout: Duration) -> anyhow::Result<Self> {
        let http = insight_http_client::client_builder()?
            .timeout(timeout)
            .build()?;

        Ok(Self {
            http,
            api_base: api_base.trim_end_matches('/').to_owned(),
        })
    }

    pub async fn message(
        &self,
        token: &Zeroizing<String>,
        model: &str,
        max_tokens: u32,
        system: &str,
        user: &str,
    ) -> Result<Answer, AnthropicError> {
        let body = MessagesRequest {
            model,
            max_tokens,
            system,
            messages: vec![Message {
                role: "user",
                content: user,
            }],
        };

        let response = self.post(token, &body).await?;

        let parsed: MessagesResponse = response.json().await.map_err(|error| {
            tracing::error!(error = %error, "the model answer could not be read");
            AnthropicError::Failed
        })?;

        Ok(Answer {
            text: parsed.text(),
            usage: Usage {
                input_tokens: parsed.usage.input_tokens,
                output_tokens: parsed.usage.output_tokens,
            },
        })
    }

    pub async fn messages(
        &self,
        token: &Zeroizing<String>,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, AnthropicError> {
        let response = self.post(token, body).await?;

        response.json().await.map_err(|error| {
            tracing::error!(error = %error, "the model answer could not be read");
            AnthropicError::Failed
        })
    }

    async fn post(
        &self,
        token: &Zeroizing<String>,
        body: &impl Serialize,
    ) -> Result<reqwest::Response, AnthropicError> {
        let response = self
            .http
            .post(format!("{}/v1/messages", self.api_base))
            .header("x-api-key", token.as_str())
            .header("anthropic-version", ANTHROPIC_VERSION)
            .json(body)
            .send()
            .await
            .map_err(|error| transport_error(&error))?;

        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(AnthropicError::TokenRejected);
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
            tracing::warn!(status = %status, "the model call was refused upstream");
            return Err(AnthropicError::Unavailable);
        }
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let refusal = UpstreamRefusal::parse(&body);
            tracing::error!(
                status = %status,
                error_type = %refusal.kind,
                error_message = %refusal.message,
                "the model call failed upstream"
            );
            return Err(AnthropicError::Failed);
        }

        Ok(response)
    }
}

fn transport_error(error: &reqwest::Error) -> AnthropicError {
    if error.is_timeout() {
        return AnthropicError::Timeout;
    }
    tracing::error!(error = %error, "the model could not be reached");
    AnthropicError::Failed
}

#[derive(Debug, PartialEq, Eq)]
struct UpstreamRefusal {
    kind: String,
    message: String,
}

impl UpstreamRefusal {
    fn parse(body: &str) -> Self {
        let error = serde_json::from_str::<ErrorBody>(body)
            .map(|parsed| parsed.error)
            .unwrap_or_default();
        let message = if error.message.is_empty() && error.kind.is_empty() {
            body
        } else {
            &error.message
        };

        Self {
            kind: error.kind,
            message: message.chars().take(LOGGED_ERROR_MESSAGE_CHARS).collect(),
        }
    }
}

#[derive(Default, Deserialize)]
struct ErrorBody {
    #[serde(default)]
    error: ErrorDetail,
}

#[derive(Default, Deserialize)]
struct ErrorDetail {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    message: String,
}

#[derive(Serialize)]
struct MessagesRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    system: &'a str,
    messages: Vec<Message<'a>>,
}

#[derive(Serialize)]
struct Message<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Deserialize)]
struct MessagesResponse {
    #[serde(default)]
    content: Vec<ContentBlock>,
    #[serde(default)]
    usage: UsageBody,
}

impl MessagesResponse {
    fn text(&self) -> String {
        self.content
            .iter()
            .filter(|block| block.kind == "text")
            .map(|block| block.text.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

#[derive(Deserialize)]
struct ContentBlock {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    text: String,
}

#[derive(Default, Deserialize)]
struct UsageBody {
    #[serde(default)]
    input_tokens: u32,
    #[serde(default)]
    output_tokens: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_joins_every_text_block_and_skips_the_rest() -> Result<(), serde_json::Error> {
        let parsed: MessagesResponse = serde_json::from_value(serde_json::json!({
            "content": [
                { "type": "text", "text": "first" },
                { "type": "thinking", "text": "hidden" },
                { "type": "text", "text": "second" },
            ],
            "usage": { "input_tokens": 12, "output_tokens": 7 },
        }))?;

        assert_eq!(parsed.text(), "first\n\nsecond");
        assert_eq!(parsed.usage.output_tokens, 7);
        Ok(())
    }

    #[test]
    fn a_refusal_names_the_upstream_error_type_and_a_bounded_message() {
        let long = "x".repeat(LOGGED_ERROR_MESSAGE_CHARS + 50);
        let cases = [
            (
                serde_json::json!({
                    "type": "error",
                    "error": { "type": "invalid_request_error", "message": "tools.0: bad schema" },
                })
                .to_string(),
                ("invalid_request_error", "tools.0: bad schema".to_owned()),
            ),
            (
                serde_json::json!({ "error": { "type": "invalid_request_error", "message": long } })
                    .to_string(),
                ("invalid_request_error", "x".repeat(LOGGED_ERROR_MESSAGE_CHARS)),
            ),
            (
                "not json".to_owned(),
                ("", "not json".to_owned()),
            ),
        ];

        for (body, (kind, message)) in cases {
            let refusal = UpstreamRefusal::parse(&body);
            assert_eq!(refusal.kind, kind, "should read the type of: {body}");
            assert_eq!(
                refusal.message, message,
                "should bound the message of: {body}"
            );
        }
    }

    #[test]
    fn an_answer_with_no_content_is_empty_rather_than_an_error() -> Result<(), serde_json::Error> {
        let parsed: MessagesResponse = serde_json::from_value(serde_json::json!({}))?;

        assert_eq!(parsed.text(), "");
        Ok(())
    }
}
