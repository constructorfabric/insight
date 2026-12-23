mod anthropic;
mod conversation;
mod prompt;
mod proposal;
mod tools;

use serde::Deserialize;
use thiserror::Error;
use utoipa::ToSchema;

use anthropic::HostModel;
use conversation::{converse, thread};
use prompt::system_prompt;
pub(crate) use proposal::{Proposal, Proposed};

use crate::v3::domain::access::TenantId;
use crate::v3::domain::definition::{DefinitionKind, Listed};
use crate::v3::domain::query::metric_query::{MetricQueryError, QueryScope};

/// One turn of the conversation so far. The reader's panel keeps the thread
/// and sends it back, because the service stores no session.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub(crate) struct Turn {
    /// `user` or `assistant`; anything else is dropped before the call.
    pub(crate) role: String,
    pub(crate) content: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Catalogue {
    built: Vec<(DefinitionKind, Vec<Listed>)>,
}

impl Catalogue {
    pub(crate) fn new(built: Vec<(DefinitionKind, Vec<Listed>)>) -> Self {
        Self { built }
    }

    fn is_empty(&self) -> bool {
        self.built.iter().all(|(_, listed)| listed.is_empty())
    }

    fn built(&self) -> &[(DefinitionKind, Vec<Listed>)] {
        &self.built
    }
}

#[derive(Debug)]
pub(crate) struct Ask<'a> {
    pub(crate) tenant: TenantId,
    pub(crate) message: &'a str,
    pub(crate) turns: &'a [Turn],
    pub(crate) datasets: &'a str,
    pub(crate) catalogue: &'a Catalogue,
    pub(crate) allowed: &'a [String],
    pub(crate) schemas: &'a dyn Schemas,
    pub(crate) people: &'a QueryScope,
}

#[async_trait::async_trait]
pub(crate) trait Schemas: Send + Sync + std::fmt::Debug {
    async fn describe(&self, datasets: &[String]) -> String;
}

#[derive(Debug, Error)]
pub(crate) enum ChatError {
    #[error("the model reply was not valid JSON")]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Metric(#[from] MetricQueryError),
    #[error("there is no dataset named `{dataset}`; the datasets are: {known}")]
    UnknownDataset { dataset: String, known: String },
    #[error("a metric reads one of the datasets; the datasets are: {known}")]
    NoDataset { known: String },
    #[error("a create must carry at least one metric, widget or dashboard")]
    EmptyCreate,
    #[error("two {kind} in one create are both named `{name}`; give each its own name")]
    SharedName { kind: &'static str, name: String },
    #[error("the model kept asking what the datasets declare instead of answering")]
    TooManyLookups,
    #[error("the key was rejected upstream")]
    TokenRejected,
    #[error("the model is unavailable right now")]
    Unavailable,
    #[error("the model did not answer in time")]
    Timeout,
    #[error("the model call failed")]
    Failed,
    #[error("this instance has no Anthropic key, so the assistant cannot answer")]
    NoKey,
    #[error("AI assistance is off for this tenant")]
    Disabled,
    #[error("every model call slot is in use")]
    Busy,
}

impl ChatError {
    pub(super) fn feedback(&self) -> String {
        match self {
            Self::Json(error) => error.to_string(),
            Self::Metric(_)
            | Self::UnknownDataset { .. }
            | Self::NoDataset { .. }
            | Self::EmptyCreate
            | Self::SharedName { .. }
            | Self::TooManyLookups
            | Self::TokenRejected
            | Self::Unavailable
            | Self::Timeout
            | Self::Failed
            | Self::NoKey
            | Self::Disabled
            | Self::Busy => self.to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ChatClient {
    backend: ChatBackend,
}

#[derive(Debug, Clone)]
enum ChatBackend {
    Host(crate::v3::host::Host),
    Keyless,
    #[cfg(test)]
    Scripted(fn() -> Proposal),
}

impl ChatClient {
    pub(crate) fn hosted(host: crate::v3::host::Host) -> Self {
        Self {
            backend: ChatBackend::Host(host),
        }
    }

    pub(crate) fn keyless() -> Self {
        Self {
            backend: ChatBackend::Keyless,
        }
    }

    #[cfg(test)]
    pub(crate) fn scripted(build: fn() -> Proposal) -> Self {
        Self {
            backend: ChatBackend::Scripted(build),
        }
    }

    pub(crate) async fn propose(&self, ask: &Ask<'_>) -> Result<Proposal, ChatError> {
        match &self.backend {
            ChatBackend::Keyless => Err(ChatError::NoKey),
            #[cfg(test)]
            ChatBackend::Scripted(build) => Ok(build()),
            ChatBackend::Host(host) => {
                let Some(model) = host.ai_model() else {
                    return Err(ChatError::NoKey);
                };
                let transport = HostModel::new(model.as_ref(), ask.tenant);
                converse(
                    &transport,
                    ask.schemas,
                    &system_prompt(ask.datasets, ask.catalogue),
                    thread(ask.turns, ask.message),
                    ask.allowed,
                    ask.people,
                )
                .await
            }
        }
    }
}

#[cfg(test)]
mod tests;
