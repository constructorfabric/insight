use axum::http::request::Parts;
use rmcp::handler::server::tool::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use insight_audit::{Action, Target};

use super::auth::{McpAdministrator, McpDataWrite};
use super::tools::{CustomSurfaces, refuse};
use crate::api::TenantState;
use crate::api::audit::{Audit, DATASET};
use crate::domain::access::{Caller, PersonId, TenantId};
use crate::domain::dataset_ingest::{Batch, IngestError, Submitted};
use crate::domain::definition::DefinitionId;
use crate::store::dataset_tables::Tenant;

pub(crate) const MAX_TOOL_RECORDS: usize = 100;

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct PutRecordsRequest {
    /// The dataset the records belong to, as `list_datasets` names it.
    pub(crate) dataset: String,
    /// 1 to 100 records.
    pub(crate) records: Vec<RecordRequest>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct RecordRequest {
    /// The record's name, unique in the dataset: 1 to 256 bytes. A record
    /// sent again under the same key is not stored twice.
    pub(crate) key: String,
    /// The record, a JSON value the dataset's field paths read.
    pub(crate) raw_data: Value,
}

#[tool_router(router = records_tool_router, vis = "pub(super)")]
impl CustomSurfaces {
    #[tool(
        name = "put_records",
        description = "Stores up to 100 records in a declared dataset in one call: {\"dataset\": \"commits\", \"records\": [{\"key\": \"c-1\", \"raw_data\": {\"day\": \"2026-01-05\", \"lines\": 12}}]}. `key` names the record in the dataset; a record sent again under a key the dataset holds is skipped, so a repeated call adds nothing. Answers how many records were stored and how many were already there. One bad record refuses the whole call and names it by its index. For more records, use `POST /api/v3/v1/raw-data/batch?dataset=<name>` over HTTP."
    )]
    async fn put_records(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<PutRecordsRequest>,
    ) -> CallToolResult {
        let Some(caller) = parts
            .extensions
            .get::<McpAdministrator>()
            .and_then(|McpAdministrator(subject)| PersonId::parse(subject))
            .map(|person| Caller::administrator(person, self.tenant()))
        else {
            return refuse("only an administrator stores records");
        };
        if parts.extensions.get::<McpDataWrite>().is_none() {
            return refuse("a personal API token stores records only with the v3:data-write scope");
        }

        tracing::info!(caller = %caller.person, dataset = request.dataset, "storing records over MCP");

        put_records(
            &self.view(),
            self.tenant(),
            self.audit(&parts, caller),
            request,
        )
        .await
    }
}

pub(crate) async fn put_records(
    view: &TenantState<'_>,
    tenant: TenantId,
    audit: Audit<'_>,
    request: PutRecordsRequest,
) -> CallToolResult {
    let Ok(dataset) = DefinitionId::parse(&request.dataset) else {
        return not_ready(&request.dataset);
    };
    let submitted = request
        .records
        .into_iter()
        .map(|record| Submitted {
            key: record.key,
            raw_data: record.raw_data,
        })
        .collect();
    let batch = match Batch::parse(submitted, MAX_TOOL_RECORDS) {
        Ok(batch) => batch,
        Err(refused) => return refuse(&refused.to_string()),
    };

    match view
        .dataset_ingest()
        .receive_batch(Tenant::from(tenant), &dataset, batch)
        .await
    {
        Ok(landed) => {
            audit.emit(
                Action::DatasetRecordsIngested,
                Target::new(DATASET, dataset.as_str()),
                json!({ "received": landed.received, "stored": landed.stored }),
            );
            CallToolResult::structured(json!({
                "dataset": dataset.as_str(),
                "received": landed.received,
                "stored": landed.stored,
                "duplicates": landed.received - landed.stored,
            }))
        }
        Err(error) => ingest_refusal(&dataset, error),
    }
}

fn not_ready(named: &str) -> CallToolResult {
    refuse(&format!(
        "no dataset named `{named}` is ready to take records; list_datasets names the ones that are"
    ))
}

fn ingest_refusal(dataset: &DefinitionId, error: IngestError) -> CallToolResult {
    match error {
        IngestError::NotReady => not_ready(dataset.as_str()),
        IngestError::Batch(refused) => refuse(&refused.to_string()),
        IngestError::Table(_) if error.spent_quota().is_some() => {
            let wait = error
                .spent_quota()
                .map_or(0, |quota| quota.retry_after().as_secs());
            refuse(&format!(
                "the warehouse quota of this tenant is spent; send the same call again in {wait} s"
            ))
        }
        IngestError::Table(crate::store::dataset_tables::DatasetTableError::ReadOnly) => {
            refuse("the dataset table does not take records yet; send the same call again in 1 s")
        }
        IngestError::Table(crate::store::dataset_tables::DatasetTableError::Timeout) => {
            refuse("the records were not stored in time; send the same call again")
        }

        IngestError::Unreadable(_)
        | IngestError::Table(_)
        | IngestError::Store(_)
        | IngestError::Interrupted => {
            tracing::error!(error = ?error, "records sent over MCP were not stored");
            refuse("the records were not stored; send the same call again later")
        }
    }
}

#[cfg(test)]
mod tests;
