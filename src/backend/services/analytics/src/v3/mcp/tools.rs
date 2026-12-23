use std::sync::Arc;

use axum::http::request::Parts;
use futures::future::BoxFuture;
use insight_audit::{Action, Target};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::Extension;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Tool};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use insight_mcp::{AUTHOR_SCOPE, Grant as TokenGrant, ToolSet};

use crate::v3::api::audit::{
    Audit, DASHBOARD, DATASET, FOLDER, METRIC, PERSON_ROLE, SCORING_CONFIG, SCORING_ROLE,
};
use crate::v3::api::definitions::{dashboards_json, listed_json, owner_json};
use crate::v3::api::folders::{folder_json, folders_json, holding_json};
use crate::v3::api::tags::{names_json, tags_json};
use crate::v3::api::{AppState, TenantState};
use crate::v3::domain::access::{Caller, FolderAccess, Grantee, Level, PersonId, TenantId};
use crate::v3::domain::dashboards::DashboardQuery;
use crate::v3::domain::data_write::may_write_data;
use crate::v3::domain::dataset_lifecycle::DatasetChangeError;
use crate::v3::domain::definition::{DefinitionId, DefinitionKind, DefinitionLabel, Page};
use crate::v3::domain::folders::{self, FolderError, FolderId, FolderName, SeenFolder};
use crate::v3::domain::kinds::dashboard::Item;
use crate::v3::domain::personal::PersonalSettings;
use crate::v3::domain::query::metric_query::{MetricQuery, MetricRunner, RunResult};
use crate::v3::domain::query::time_window::WindowRequest;
use crate::v3::domain::sharing::{
    AdministratorsError, Directory, Grant, Shared, Sharing, SharingError,
};
use crate::v3::domain::surfaces::CustomError;
use crate::v3::domain::tags::{self, TagError, TagName, TagSet};
use crate::v3::domain::violation::said;
use crate::v3::store::catalog::{CatalogError, TableSchema};

#[cfg(test)]
mod share_live_tests;
#[cfg(test)]
mod tests;

const DESCRIBE_LIMIT: usize = 20;
const MAIN_ROLE_RULE: &str = "main_role_rule";

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct KindRequest {
    /// Which kind of definition to list.
    pub(crate) kind: DefinitionKind,
    /// How many definitions to answer with: 1 to 200, 50 by default.
    pub(crate) limit: Option<u64>,
    /// How many definitions to skip, for the page after the first.
    pub(crate) offset: Option<u64>,
    /// Dashboards only: a folder id from `list_folders`, or `unfiled` for the
    /// dashboards in no folder. Leave it out to list every one.
    pub(crate) folder: Option<String>,
    /// Dashboards only: tag names from `list_tags`, to list the dashboards
    /// carrying any of them. Combines with `folder`.
    pub(crate) tags: Option<Vec<String>>,
    /// Dashboards only: `me` for your own dashboards, `shared` for those
    /// that reach you through a grant or a folder. Leave it out to list every
    /// one you see.
    pub(crate) owned: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct SearchRequest {
    /// Which kind of definition to look through.
    pub(crate) kind: DefinitionKind,
    /// Text to look for in a name or in a stored body — a table name finds
    /// every metric that reads it. Blank returns everything of that kind.
    pub(crate) query: String,
    /// How many definitions to answer with: 1 to 200, 50 by default.
    pub(crate) limit: Option<u64>,
    /// How many definitions to skip, for the page after the first.
    pub(crate) offset: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct IdRequest {
    /// Which kind of definition the id belongs to.
    pub(crate) kind: DefinitionKind,
    /// The definition's id, as `list_definitions` and `search_definitions`
    /// answer it - not its name.
    pub(crate) id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct RunRequest {
    /// The stored metric's id, as `list_definitions` answers it.
    pub(crate) id: String,
    /// Which window to answer over: `PDC` (the last complete day), `P7D`,
    /// `P30D`, `PMC` (the last complete calendar month), `PQC` (the last
    /// complete calendar quarter), `P1Y`, `inf` (every dated row), or an
    /// ISO 8601 date interval such as `2026-08-01/2026-09-01`, whose end
    /// date is excluded. Relative windows count back from now, so one that
    /// starts after the newest row answers no rows rather than sliding back
    /// to the last day that has them. Omit it to read every row, as a run
    /// with no options always has.
    pub(crate) range: Option<String>,
    /// Whether the answer comes one row per time bucket. `false` answers one
    /// row for the whole window, which is what a total is. `true` by
    /// default.
    pub(crate) bucket: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct PersonalRequest {
    /// The stored metric's id, as `list_definitions` answers it.
    pub(crate) metric: String,
    /// How the metric reads as a personal metric.
    pub(crate) settings: PersonalSettings,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct MetricRequest {
    /// The stored metric's id, as `list_definitions` answers it.
    pub(crate) metric: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct GranteeRequest {
    /// The stored metric's id, as `list_definitions` answers it.
    pub(crate) metric: String,
    /// A person id (a UUID), or `everyone` for every person.
    pub(crate) grantee: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ArrangeRequest {
    /// The id of the dashboard to lay out. It must already exist.
    pub(crate) id: String,
    /// Everything the dashboard draws, top to bottom. Each entry names
    /// exactly one of `widget` (a stored widget's id), `heading` (a section title
    /// over the widgets that follow) or `text` (a line of prose between
    /// them). A widget entry may add `size`: `small`, `medium` or `large`.
    pub(crate) items: Vec<Item>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct TablesRequest {
    /// Only this database's tables. Leave it out to list every database.
    pub(crate) database: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct DescribeTablesRequest {
    /// Tables as `database.table`, at most 20 at a time. A bare table name
    /// means it in every database that has one.
    pub(crate) tables: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct FolderRequest {
    /// 1 to 64 characters.
    pub(crate) name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct EntryRequest {
    /// The id of the dashboard.
    pub(crate) dashboard: String,
    /// The folder's id from `list_folders`.
    pub(crate) folder: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct TagsRequest {
    /// The id of the dashboard to tag. It must already exist.
    pub(crate) id: String,
    /// Every tag the dashboard carries from now on, replacing what it had:
    /// each 1 to 32 characters, at most 10. `[]` removes them all.
    pub(crate) tags: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct PutRequest {
    /// The dataset's name. An existing dataset of that name is replaced.
    pub(crate) name: String,
    /// The declaration.
    pub(crate) body: Value,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct WriteRequest {
    /// The id of the definition to replace, as `list_definitions` answers it.
    /// Leave it out to create a new definition, whose id is answered.
    pub(crate) id: Option<String>,
    /// What a reader calls it: 1 to 128 characters, free text. Names are not
    /// unique, so reusing one creates a second definition rather than
    /// replacing the first.
    pub(crate) name: String,
    /// The definition body.
    pub(crate) body: Value,
}

#[derive(Clone)]
pub(crate) struct CustomSurfaces {
    state: Arc<AppState>,
    tool_router: ToolRouter<Self>,
}

impl std::fmt::Debug for CustomSurfaces {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("CustomSurfaces").finish()
    }
}

impl CustomSurfaces {
    pub(crate) fn new(state: Arc<AppState>) -> Self {
        Self {
            state,
            tool_router: Self::tool_router()
                + Self::alert_tool_router()
                + Self::personal_tool_router()
                + Self::scoring_tool_router()
                + Self::records_tool_router(),
        }
    }

    pub(super) fn state(&self) -> &AppState {
        &self.state
    }

    pub(super) fn view(&self, tenant: TenantId) -> TenantState<'_> {
        self.state.of(tenant)
    }

    pub(super) fn view_of(&self, parts: &Parts) -> Result<TenantState<'_>, CallToolResult> {
        subject(parts).map(|caller| self.state.of(caller.tenant))
    }

    pub(super) fn audit(&self, parts: &Parts, caller: Caller) -> Audit<'_> {
        Audit::of_mcp(&self.state, parts, caller)
    }

    fn audit_definition(
        &self,
        parts: &Parts,
        caller: Caller,
        action: Action,
        kind: DefinitionKind,
        id: &DefinitionId,
        details: Value,
    ) {
        self.audit(parts, caller)
            .emit(action, Target::new(kind.singular(), id.as_str()), details);
    }

    async fn read_page(
        &self,
        caller: Caller,
        kind: DefinitionKind,
        asked: Asked<'_>,
    ) -> CallToolResult {
        let page = match Page::parse(asked.limit, asked.offset) {
            Ok(page) => page,
            Err(error) => return refuse(&error.to_string()),
        };
        let query = match DashboardQuery::parse(
            kind,
            asked.needle,
            asked.folder,
            asked.tags,
            asked.owned,
            None,
        ) {
            Ok(query) => query,
            Err(error) => return refuse(&error.to_string()),
        };

        let view = self.view(caller.tenant);

        let surfaces = view.surfaces(caller);
        let found = match kind.library() {
            Some(library) => surfaces
                .page(library, &query.needle, page)
                .await
                .map(|found| (listed_json(&found.items), found.total)),
            None => surfaces
                .page_dashboards(&query, page)
                .await
                .map(|found| (dashboards_json(&found.items, None), found.total)),
        };

        match found {
            Ok((items, total)) => CallToolResult::structured(json!({
                "items": items,
                "total": total,
                "limit": page.limit(),
                "offset": page.offset(),
            })),
            Err(error) => tool_error(&error),
        }
    }

    async fn write(
        &self,
        parts: &Parts,
        kind: DefinitionKind,
        request: WriteRequest,
    ) -> CallToolResult {
        let caller = match subject(parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let name = match DefinitionLabel::parse(&request.name) {
            Ok(name) => name,
            Err(error) => return refuse(&error.to_string()),
        };
        let view = self.view(caller.tenant);
        let surfaces = view.surfaces(caller);
        let Some(raw) = request.id else {
            return match surfaces.create(kind, &name, &request.body).await {
                Ok(id) => {
                    let details = json!({ "name": name.as_str() });
                    self.audit_definition(
                        parts,
                        caller,
                        Action::DefinitionCreated,
                        kind,
                        &id,
                        details,
                    );
                    written(&id, &name, true)
                }
                Err(error) => tool_error(&error),
            };
        };

        let id = match parse_id(kind, &raw) {
            Ok(id) => id,
            Err(refusal) => return refusal,
        };
        match surfaces.replace(kind, &id, &name, &request.body).await {
            Ok(()) => {
                let details = json!({ "name": name.as_str() });
                self.audit_definition(parts, caller, Action::DefinitionUpdated, kind, &id, details);
                written(&id, &name, false)
            }
            Err(error) => tool_error(&error),
        }
    }

    async fn read_dashboard(&self, caller: Caller, id: &DefinitionId) -> CallToolResult {
        let view = self.view(caller.tenant);
        let surfaces = view.surfaces(caller);
        let stored = match surfaces.read(DefinitionKind::Dashboard, id).await {
            Ok(stored) => stored,
            Err(error) => return tool_error(&error),
        };
        let seen = match surfaces.seen(id).await {
            Ok(seen) => seen,
            Err(error) => return tool_error(&error),
        };
        let folders = match self
            .view(caller.tenant)
            .folders()
            .folders_holding(id, caller)
            .await
        {
            Ok(folders) => folders,
            Err(error) => return folder_refusal(&error),
        };

        match self.view(caller.tenant).tags().tags_of(id).await {
            Ok(tags) => CallToolResult::structured(json!({
                "id": id.as_str(),
                "name": stored.name,
                "body": stored.body,
                "owner_person_id": owner_json(seen.owner),
                "access": seen.access.as_str(),
                "carries": seen.entry.carries(),
                "folders": folders.iter().map(holding_json).collect::<Vec<_>>(),
                "tags": names_json(&tags),
            })),
            Err(error) => tag_refusal(&error),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Asked<'a> {
    needle: &'a str,
    limit: Option<u64>,
    offset: Option<u64>,
    folder: Option<&'a str>,
    tags: &'a [String],
    owned: Option<&'a str>,
}

#[tool_router]
impl CustomSurfaces {
    #[tool(
        name = "list_definitions",
        description = "Lists the stored metrics, widgets or dashboards as `items`, each with its `id` and its `name`, one page at a time, ordered by name. Every other tool addresses a definition by its id; the name is a label people read and two definitions may share one. Start here before writing, so an existing definition is replaced by its id rather than duplicated under the same name. Answers `total`: when it exceeds the page, ask again with `offset`. Pass `folder` to list only the dashboards in one folder, or `unfiled` for those in none, and `tags` to list only the dashboards carrying any of them; the two combine."
    )]
    async fn list_definitions(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<KindRequest>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let tags = request.tags.unwrap_or_default();
        let asked = Asked {
            needle: "",
            limit: request.limit,
            offset: request.offset,
            folder: request.folder.as_deref(),
            tags: &tags,
            owned: request.owned.as_deref(),
        };

        self.read_page(caller, request.kind, asked).await
    }

    /// Find definitions by name or by what their body says.
    #[tool(
        description = "Search metrics, widgets or dashboards. Matches the name and the stored body, so a table or column name finds every definition that reads it. Answers `items` with each match's `id` and `name`, paged like list_definitions, and the same `total`."
    )]
    async fn search_definitions(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<SearchRequest>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let asked = Asked {
            needle: &request.query,
            limit: request.limit,
            offset: request.offset,
            folder: None,
            tags: &[],
            owned: None,
        };

        self.read_page(caller, request.kind, asked).await
    }

    #[tool(
        name = "arrange_dashboard",
        description = "Lays out a dashboard that already exists, named by its `id`: the order its widgets are drawn in, and the headings and lines of prose between them. Send the whole list top to bottom — it replaces the previous one. The name and the rest of the body, such as the title, `time_ranges` and `default_range`, are kept. Every widget it names, by id, must already exist. A widget item may add `size`: `small` (a quarter of the row), `medium` (half of the row) or `large` (the full row). An item without a size is drawn `medium`, so send each size again with the list."
    )]
    async fn arrange_dashboard(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<ArrangeRequest>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let id = match parse_id(DefinitionKind::Dashboard, &request.id) {
            Ok(id) => id,
            Err(refusal) => return refusal,
        };

        match self
            .view(caller.tenant)
            .surfaces(caller)
            .arrange(&id, &request.items)
            .await
        {
            Ok(body) => {
                self.audit_definition(
                    &parts,
                    caller,
                    Action::DefinitionUpdated,
                    DefinitionKind::Dashboard,
                    &id,
                    json!({}),
                );
                CallToolResult::structured(body)
            }
            Err(error) => tool_error(&error),
        }
    }

    #[tool(
        name = "get_definition",
        description = "Reads one definition by its `id`, answering its `id`, its `name` and its stored `body`, so it can be inspected or amended rather than rewritten from scratch. A dashboard also answers the `folders` you see holding it and the `tags` it carries. Neither is part of the body: add_to_folder and remove_from_folder change the folders and set_dashboard_tags the tags."
    )]
    async fn get_definition(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(IdRequest { kind, id }): Parameters<IdRequest>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let parsed = match parse_id(kind, &id) {
            Ok(parsed) => parsed,
            Err(refusal) => return refusal,
        };
        if kind == DefinitionKind::Dashboard {
            return self.read_dashboard(caller, &parsed).await;
        }

        match self
            .view(caller.tenant)
            .surfaces(caller)
            .read(kind, &parsed)
            .await
        {
            Ok(stored) => CallToolResult::structured(json!({
                "id": id,
                "name": stored.name,
                "body": stored.body,
            })),
            Err(error) => tool_error(&error),
        }
    }

    #[tool(
        name = "put_metric",
        description = "Creates a metric, or replaces one: pass `name`, the label people read, and `body`; without `id` a new metric is created and its `id` answered, with the `id` of a stored metric that metric is replaced. A metric is a declarative query over one warehouse table or one dataset. Over a table, the body names it as `database.table` - a table of gold, silver, identity or another database that has an `insight_tenant_id` column; bronze, staging and the system databases are closed, and a table without that column is refused - and reads its columns; a `column` holding JSON is read into with `json`, a dot-separated key path: {\"table\": \"silver.class_ai_assistant_usage\", \"time\": {\"column\": \"day\"}, \"fields\": [{\"column\": \"tool\", \"type\": \"string\", \"as_name\": \"tool\"}, {\"column\": \"surface_metrics_json\", \"json\": \"session_count\", \"type\": \"int\", \"agg\": \"sum\", \"as_name\": \"sessions\"}], \"group_by\": [\"tool\"]}. A replacing table is read through FINAL, so a row is counted once. Over a dataset, the body names the dataset and the fields to read, for example {\"dataset\": \"commits\", \"fields\": [{\"field\": \"author\", \"type\": \"string\", \"as_name\": \"author\"}, {\"field\": \"lines\", \"type\": \"int\", \"agg\": \"sum\", \"as_name\": \"total\"}], \"group_by\": [\"author\"]}. Every `field` names a field the dataset declares; `group_by` and `order_by` name what this metric produces - an `as_name`, or `bucket` for a windowed run. An `as_name` never starts with `__`. `agg` is count, count_distinct, sum, avg, min, max, last or percentile, and only a number is summed, averaged or read as a percentile. `last` reads the value of the latest row by the metric's time, so a snapshot column such as a month-to-date total reads its latest snapshot in each bucket; it needs a time source. Rows that share the latest time give any one of their values, so group by the entity that each snapshot describes, such as the account, to keep one latest row in each group: {\"fields\": [{\"column\": \"account\", \"type\": \"string\", \"as_name\": \"account\"}, {\"column\": \"used_to_date\", \"type\": \"int\", \"agg\": \"last\", \"as_name\": \"used\"}], \"group_by\": [\"account\"]}. `count` alone counts the rows and names no field. `count_distinct` counts the different values of the field it reads, and a person field counts each person once, so over rows kept one per person per day it gives the people active in each bucket: {\"field\": \"person\", \"type\": \"string\", \"agg\": \"count_distinct\", \"as_name\": \"active_people\"}. A percentile names its level `p`, more than 0 and less than 1, and interpolates between the two nearest values in the unit of its field, so p50 is the median: {\"column\": \"cycle_hours\", \"type\": \"float\", \"agg\": \"percentile\", \"p\": 0.85, \"as_name\": \"cycle_p85\", \"unit\": \"h\"}. A group with no row for a percentile reads null. Add `time` to window by a field other than the dataset's own main date: {\"time\": {\"field\": \"merged\"}}. A windowed run that aggregates over a bounded range answers a row for every `bucket` from the first bucket the range holds whole to the end of the range, for each `group_by` series, once the range holds any row: in a bucket with no row a count, a count_distinct or a sum reads 0, and avg, min, max, last, a percentile and a divide read null. A count, a count_distinct or a sum with `\"zero_fill\": false` reads null there too, for a measure whose missing day is unknown rather than zero. A metric over a snapshot source, whose days after the last sync are unknown, adds `\"fill_to\": \"data\"`, and its run then answers no bucket after the last bucket that holds a row; an event metric, such as a count of deploys, keeps the default `\"window\"` so that a day with no event reads 0. A bucket that the range starts part way through answers only when it holds a row, and its value counts the part of the bucket inside the range, so the buckets total what the whole range totals; a week or a month bucket of that kind takes the day the range starts as its `bucket`. Each series stays whole: when the series times the buckets pass the `limit`, the run keeps the series that rank first and fit, and the answer says `reached_limit: true`. The series rank by the value that `order_by` names: a count or a sum by its total over the window, any other value by its highest, or its lowest when `order_by` is ascending. With no such `order_by`, they rank in the order of their keys. A range whose buckets do not fit the `limit` answers only the buckets that hold a row, and the answer says `reached_limit: true`. Over the unbounded range `inf`, a run answers only the buckets that hold a row. `max_range` caps the range a reader picks, as an ISO duration such as \"P1Y\". `grain`, one of hour, day, week or month, fixes the bucket of a windowed run whatever the range, so {\"grain\": \"month\"} keeps a monthly chart monthly on a quarter range; a composite buckets by the grain its metrics fix, and two metrics that fix different grains do not combine. The previous period of a calendar range is the calendar month or quarter before, and it can be one or two days longer. A numeric field whose values are durations names their unit, one of ms, s, min, h or d: {\"column\": \"duration_s\", \"type\": \"int\", \"agg\": \"avg\", \"as_name\": \"average_duration\", \"unit\": \"s\"}; a field that is not a number takes no unit. A numeric field whose values are amounts of money names their currency as an ISO 4217 code: {\"column\": \"cost\", \"type\": \"float\", \"agg\": \"sum\", \"as_name\": \"spend\", \"money\": {\"currency\": \"USD\"}}; a column that holds cents adds `\"cents\": true`, and the metric then answers whole units: 1250 cents read as 12.5 in a run, on a board and in an alert condition. Money takes no `unit` and no `percent`. A `divide` of a money field names no other currency and takes no `cents`, since that field is already in whole units; a divide of money by a value that is not money answers in that currency with no `money` of its own, and money divided by money is a plain ratio. A field takes an optional `label`, 1 to 64 characters on one line, that a board shows for its column in place of the `as_name`: {\"column\": \"session_count\", \"type\": \"int\", \"agg\": \"sum\", \"as_name\": \"code_sessions\", \"label\": \"Code sessions\"}; without a label, a board writes the `as_name` with spaces, so code_sessions shows as Code sessions. Optional `filters`, `order_by` and `limit`; a filter's `op` is eq, ne, gt, gte, lt, lte or in, and `in` takes a list of 1 to 1000 values of a string, an int or a float field, compared in the type of the filter, so a text list matches an enum column: {\"column\": \"author\", \"type\": \"string\", \"op\": \"in\", \"value\": [\"ci-bot\", \"release-bot\"]}; a filter may read the time column too, such as a first day that narrows every range: {\"column\": \"day\", \"type\": \"string\", \"op\": \"gte\", \"value\": \"2026-09-01\"}. A field with `agg` takes `when`, conditions shaped like `filters` that apply to that field alone, so one metric can count each stage of a funnel: {\"agg\": \"count\", \"type\": \"int\", \"as_name\": \"joined\", \"when\": [{\"field\": \"stage\", \"type\": \"string\", \"op\": \"eq\", \"value\": \"joined\"}]}. `top` keeps the groups with the highest totals and folds the rest: {\"top\": {\"by\": \"sessions\", \"n\": 10, \"other\": true}} ranks the first `group_by` entry other than `bucket` by its total of `by`, a count or a sum but not a count_distinct, over the whole window and every series, so each bucket and each series keeps the same groups; a tie goes to the name that sorts first. `other: true` adds the rest as one group named Other, a string gives that group a different name, and false or null, the default, leaves the rest out. A group with the same name as the folded group keeps its own row, so two rows can show that name; give `other` a name that no group has. To fold the rest, the ranked group must be text and every value must fold: a count or a sum adds up, a min or a max keeps the lowest or the highest, and a divide is calculated again from its folded parts; an avg, a count_distinct or a percentile is refused. `limit` still cuts the rows after `top`, and a bucketed run over a bounded range keeps whole groups in the order of their rank. Call list_tables and describe_tables first so the table and its columns exist, or list_datasets so the dataset and its fields do. A composite combines 2 to 4 stored metrics, each over its own table or dataset, on the keys they all group by: {\"combine\": {\"incidents\": \"<metric id>\", \"deploys\": \"<metric id>\"}, \"group_by\": [\"team\"], \"fields\": [{\"as_name\": \"incidents\", \"field\": \"incidents.count\"}, {\"as_name\": \"deploys\", \"field\": \"deploys.count\"}, {\"as_name\": \"incidents_per_deploy\", \"divide\": [\"incidents\", \"deploys\"]}]}. A field reads one combined metric's value column as `<alias>.<as_name>`, divides two earlier fields, with `percent: true` for a percentage, or adds two or more different earlier number fields of one unit and one currency, to total one measure over several sources: {\"as_name\": \"members\", \"add\": [\"a_members\", \"b_members\"]}, or subtracts the second of two earlier number fields of one unit and one currency from the first: {\"as_name\": \"idle_seats\", \"subtract\": [\"seats\", \"active_seats\"]}; a later `divide` or `order_by` can name that result. A field takes a `unit`, `money` and a `label` like a plain field; a field that reads a column keeps that column's unit and money but not its label, an `add` or a `subtract` keeps the unit and the currency of the fields it reads, unless the field names its own unit, and a `divide` of money by a value that is not money keeps that currency; a field over money (the column it reads, or the fields it adds or divides) names no other currency and takes no `cents`, since that money is already in whole units; a `unit` changes how a value reads, not the value; a count, a count_distinct or a sum reads 0 for a key its metric has no row for, so a key that only one source has totals that source's value. Every combined metric must aggregate, group by exactly the composite's `group_by` (a windowed run adds `bucket`), name no `limit` or `top`, hold each key as the same kind of value, and be dated or undated like the others. A composite takes `order_by` and `limit` and nothing else a plain metric takes, and cannot be a widget's `detail`. A bucketed composite keeps whole series in the order of their keys."
    )]
    async fn put_metric(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<WriteRequest>,
    ) -> CallToolResult {
        self.write(&parts, DefinitionKind::Metric, request).await
    }

    #[tool(
        name = "put_widget",
        description = "Creates a widget, or replaces one: pass `name` and `body`, and the `id` of a stored widget to replace it; without `id` a new widget is created and its `id` answered. A widget draws one metric, named by the metric's id, by the `as_name` that metric gives its columns: {\"type\": \"table\", \"metric\": \"<metric id>\", \"columns\": [\"actor\", \"total\"]} or {\"type\": \"line\", \"metric\": \"<metric id>\", \"x\": \"actor\", \"y\": \"total\"}. A bar stacks by an optional `series` column, one segment and colour per value, stacked in name order: {\"type\": \"bar\", \"metric\": \"<metric id>\", \"x\": \"bucket\", \"y\": \"runs\", \"series\": \"outcome\"}. A bar, line, area, heatmap or funnel writes its values on the chart by default, and `labels: false` turns them off; a bar with `labels: false` still writes them where every bar has room for one: {\"type\": \"bar\", \"metric\": \"<metric id>\", \"x\": \"bucket\", \"y\": \"runs\", \"labels\": false}. A pie shows the value and the share of each slice in its legend, and `labels: false` leaves out the share. `colors` gives a series value a tone instead of a palette colour - `success`, `danger`, `warning`, `info` or `neutral` - or a hex colour of `#` and six hex digits: {\"colors\": {\"completed\": \"success\", \"refused\": \"danger\", \"queued\": \"#2F80ED\"}}. A bar takes `horizontal: true` to draw its bars across, and `stack: \"percent\"` with a `series` to stack each bar to 100%. A line or an area takes a `series` column too, for one line per value; an area stacks them. A line, bar or area takes a `target` drawn across it, in the units a reader sees - on a percentage, 15 is 15%, and on money, 15 is 15 whole units of its currency: {\"type\": \"line\", \"metric\": \"<metric id>\", \"x\": \"bucket\", \"y\": \"merged_share\", \"target\": {\"value\": 60, \"label\": \"Goal\"}}. A line, bar or area takes a list of 2 to 8 number columns as `y`, and draws each column as one series, named by the label of the column: {\"type\": \"line\", \"metric\": \"<metric id>\", \"x\": \"bucket\", \"y\": [\"commits\", \"reviews\"]}. A widget with a list of `y` columns cannot have a `series` column, and a line or an area with a list of `y` columns writes no values on the chart. A line, bar or area with `x` of `bucket`, one `y` column and no `series` takes `compare: true` to also draw the period before the board's range as a dashed grey line, bucket by bucket: {\"type\": \"line\", \"metric\": \"<metric id>\", \"x\": \"bucket\", \"y\": \"sessions\", \"compare\": true}. The metric of a compared chart must answer one row per period: aggregated fields, no `group_by` other than `bucket` and no `limit`. The dashed line has a point only at a bucket that is complete in both windows, so a partial first or last bucket, such as today, has none. Over all time there is no period before, so the chart draws the range only. A stat takes `compare` to show the change since the period before the board's range, with `better` of higher (the default), lower or neutral: {\"type\": \"stat\", \"metric\": \"<metric id>\", \"value\": \"runs\", \"compare\": {\"better\": \"lower\"}}. A stat takes `value_of` of `range` (the default), the value over the whole range, or `last_period`, the value of the last complete hour, day, week or month of the range, by the grain the range charts by, and with `compare` the change from the period before that one; `last_period` needs a metric with a time source that answers one row per period, with aggregated fields, no `group_by` other than `bucket` and no `limit`: {\"type\": \"stat\", \"metric\": \"<metric id>\", \"value\": \"runs\", \"value_of\": \"last_period\", \"compare\": {}}. A stat draws only its number by default. It takes `sparkline: true` to also draw a small line of its value in each complete period of the range, by the grain the metric fixes or else the grain the range charts by; a reader who points at the line sees the period and its value. `sparkline` needs a metric with a time source that answers one row per period, with aggregated fields, no `group_by` other than `bucket` and no `limit`: {\"type\": \"stat\", \"metric\": \"<metric id>\", \"value\": \"runs\", \"sparkline\": true}. A heatmap colours `value` by `x` and an optional `y`; without `y` it is a calendar and `x` is `bucket`: {\"type\": \"heatmap\", \"metric\": \"<metric id>\", \"x\": \"outcome\", \"y\": \"pipeline\", \"value\": \"runs\"}. A funnel draws 2 to 12 distinct columns of one row, one stage each, in order: {\"type\": \"funnel\", \"metric\": \"<metric id>\", \"stages\": [\"opened\", \"reviewed\", \"merged\"]}. A treemap sizes a tile per `label` by `value`, grouped by an optional `group`: {\"type\": \"treemap\", \"metric\": \"<metric id>\", \"label\": \"pipeline\", \"value\": \"runs\", \"group\": \"repo\"}. A scatter places a point per row at `x` and `y`, with optional `size`, `series` and `label` columns: {\"type\": \"scatter\", \"metric\": \"<metric id>\", \"x\": \"runs\", \"y\": \"duration\", \"series\": \"repo\", \"label\": \"pipeline\"}. Any widget takes an optional `description`, 1 to 160 characters on one line, that a board shows with the widget, such as a caveat a reader needs: {\"type\": \"stat\", \"metric\": \"<metric id>\", \"value\": \"runs\", \"description\": \"Merge commits excluded\"}. A table numbers its rows by default, and `row_numbers: false` turns the numbers off: {\"type\": \"table\", \"metric\": \"<metric id>\", \"columns\": [\"actor\", \"total\"], \"row_numbers\": false}. A table column is a column name, or an object that draws a number column in a different way. A sparkline draws the column bucket by bucket as a small line in each row: {\"column\": \"commits\", \"show\": \"sparkline\"}. A table with a sparkline shows each other column over the whole range, and each sparkline shows the complete buckets of the range, at most the last 60. A sparkline draws an aggregated field of a metric that groups its rows and has a time source and no `limit`, and its table does not list `bucket`. The sparklines of a table read one row for each table row and bucket, at most 10000; when they reach 10000, each sparkline of the table is empty. A progress column draws the column as a bar with its percent of another number column or of a fixed maximum above 0: {\"column\": \"seats_used\", \"show\": \"progress\", \"of\": \"seats_bought\"} or {\"column\": \"coverage\", \"show\": \"progress\", \"of\": 100}. A progress column writes its true percent, also above 100%, where its bar is full. A value below 0 reads 0%. A click on a mark lists the rows behind it: the rows of the widget's `detail`, else of the metric it draws, narrowed to the mark by the columns the widget draws it with. `detail` names one plain metric, or a list of up to 4 plain metrics that answer the same columns in the same order, of the same kind and with the same `percent`, `exact`, `unit` and currency, and the drilldown lists their rows together; this is how a widget over an aggregating or composite metric shows the records behind a mark: {\"type\": \"heatmap\", \"metric\": \"<metric id>\", \"x\": \"bucket\", \"value\": \"deploys\", \"detail\": [\"<metric id>\", \"<metric id>\"]}. Each detail metric holds every column a click narrows by. A widget naming a column its metric does not produce is refused, and so is a stat whose `value` is not a number, so run_metric first if unsure what it yields."
    )]
    async fn put_widget(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<WriteRequest>,
    ) -> CallToolResult {
        self.write(&parts, DefinitionKind::Widget, request).await
    }

    #[tool(
        name = "put_dashboard",
        description = "Creates a dashboard, or replaces one: pass `name` and `body`, and the `id` of a stored dashboard to replace it; without `id` a new dashboard is created and its `id` answered. The body is a title, and what it draws top to bottom: {\"title\": \"Example board\", \"items\": [{\"heading\": \"Commits\"}, {\"widget\": \"<widget id>\"}, {\"text\": \"Merge commits excluded.\"}]}. Each item names exactly one of `widget` (a stored widget's id), `heading` or `text`. A widget item may add `size`: `small` (a quarter of the row), `medium` (half of the row) or `large` (the full row), as in {\"widget\": \"<widget id>\", \"size\": \"large\"}; an item without a size is drawn `medium`. Add `time_ranges` to let a reader pick the window the whole board is read over - any of `PDC`, `P7D`, `P30D`, `PMC`, `PQC`, `P1Y`, `inf` - and `default_range` for the one it opens on; a board declaring neither is read unbounded. `widgets: [\"<widget id>\"]` is the older shorthand for a list of nothing but widgets, and is still read. To reorder or caption a board that exists, call arrange_dashboard instead."
    )]
    async fn put_dashboard(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<WriteRequest>,
    ) -> CallToolResult {
        self.write(&parts, DefinitionKind::Dashboard, request).await
    }

    #[tool(
        name = "list_folders",
        description = "The folders you see - your own, those shared with you and the ownerless ones - each with its id, its owner (null when ownerless), your `access` and how many of the dashboards you see it holds, and how many you see are in none of them. Pass a folder's id to list_definitions to list its dashboards, or to add_to_folder to put one there."
    )]
    async fn list_folders(&self, Extension(parts): Extension<Parts>) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };

        match self
            .view(caller.tenant)
            .folders()
            .list_folders(caller)
            .await
        {
            Ok(listed) => CallToolResult::structured(folders_json(&listed)),
            Err(error) => folder_refusal(&error),
        }
    }

    #[tool(
        name = "create_folder",
        description = "Makes a dashboard folder of your own and answers its id. The name is 1 to 64 characters; two folders may share one, so call list_folders first to reuse one. Folders are renamed and removed in the portal, not here."
    )]
    async fn create_folder(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(FolderRequest { name }): Parameters<FolderRequest>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let name = match FolderName::parse(&name) {
            Ok(name) => name,
            Err(error) => return folder_refusal(&error),
        };

        match self
            .view(caller.tenant)
            .folders()
            .create_folder(caller.person, name)
            .await
        {
            Ok(folder) => {
                self.audit(&parts, caller).emit(
                    Action::FolderCreated,
                    Target::new(FOLDER, folder.id.to_string()),
                    json!({ "name": folder.name.as_str() }),
                );
                CallToolResult::structured(folder_json(&SeenFolder {
                    folder,
                    access: FolderAccess::Owner,
                }))
            }
            Err(error) => folder_refusal(&error),
        }
    }

    #[tool(
        name = "add_to_folder",
        description = "Puts a dashboard, named by its id, in a folder, named by its id from list_folders, that you own or edit. A dashboard may sit in any number of folders. Where you own the dashboard or hold an editor grant on it, the entry carries: whoever sees the folder sees the dashboard. Otherwise it only files it there for those who see it anyway. A dashboard with an owner goes in a folder with an owner, an ownerless one in an ownerless folder. Answers whether the entry carries. The dashboard's body is untouched."
    )]
    async fn add_to_folder(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(EntryRequest { dashboard, folder }): Parameters<EntryRequest>,
    ) -> CallToolResult {
        let (caller, parsed, into) = match entry_of(&parts, &dashboard, &folder) {
            Ok(entry) => entry,
            Err(refusal) => return refusal,
        };

        match folders::add(self.view(caller.tenant).store(), caller, into, &parsed).await {
            Ok(entry) => {
                self.audit_entry(&parts, caller, Action::FolderDashboardAdded, into, &parsed);
                CallToolResult::structured(json!({
                    "dashboard": dashboard,
                    "folder": folder,
                    "carries": entry.carries(),
                }))
            }
            Err(error) => folder_refusal(&error),
        }
    }

    #[tool(
        name = "remove_from_folder",
        description = "Takes a dashboard, named by its id, out of a folder, named by its id from list_folders, that you own or edit. The dashboard itself, and its place in every other folder, stay."
    )]
    async fn remove_from_folder(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(EntryRequest { dashboard, folder }): Parameters<EntryRequest>,
    ) -> CallToolResult {
        let (caller, parsed, from) = match entry_of(&parts, &dashboard, &folder) {
            Ok(entry) => entry,
            Err(refusal) => return refusal,
        };

        match folders::remove(self.view(caller.tenant).store(), caller, from, &parsed).await {
            Ok(()) => {
                self.audit_entry(
                    &parts,
                    caller,
                    Action::FolderDashboardRemoved,
                    from,
                    &parsed,
                );
                CallToolResult::structured(json!({
                    "dashboard": dashboard,
                    "folder": folder,
                }))
            }
            Err(error) => folder_refusal(&error),
        }
    }

    #[tool(
        name = "list_tags",
        description = "Every tag name on the dashboards you see, with how many of those carry it. Pass tag names to list_definitions to list the dashboards carrying any of them, or to set_dashboard_tags to tag one."
    )]
    async fn list_tags(&self, Extension(parts): Extension<Parts>) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };

        match self.view(caller.tenant).tags().list_tags(caller).await {
            Ok(listed) => CallToolResult::structured(tags_json(&listed)),
            Err(error) => tag_refusal(&error),
        }
    }

    #[tool(
        name = "set_dashboard_tags",
        description = "Replaces every tag a dashboard, named by its `id`, carries with `tags`: at most 10, each 1 to 32 characters. Tags belong to the dashboard's owner: a name equal to one of the owner's tags but for case is that tag, under its stored spelling, so call list_tags first; a new name makes a tag, and a tag no dashboard carries any more goes away. At most 200 tags exist per owner. `[]` removes them all. Only its owner or an editor tags a dashboard. The dashboard's body is untouched. Answers the tags the dashboard now carries."
    )]
    async fn set_dashboard_tags(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(TagsRequest { id, tags }): Parameters<TagsRequest>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let parsed = match parse_id(DefinitionKind::Dashboard, &id) {
            Ok(parsed) => parsed,
            Err(refusal) => return refusal,
        };
        let wanted = match TagSet::parse(&tags) {
            Ok(wanted) => wanted,
            Err(error) => return tag_refusal(&error),
        };

        if let Err(error) =
            tags::retag(self.view(caller.tenant).store(), caller, &parsed, &wanted).await
        {
            return tag_refusal(&error);
        }
        self.audit(&parts, caller).emit(
            Action::DashboardTagsSaved,
            Target::new(DASHBOARD, parsed.as_str()),
            json!({ "tags": wanted.names().iter().map(TagName::as_str).collect::<Vec<_>>() }),
        );

        match self.view(caller.tenant).tags().tags_of(&parsed).await {
            Ok(carried) => CallToolResult::structured(json!({
                "dashboard": id,
                "tags": names_json(&carried),
            })),
            Err(error) => tag_refusal(&error),
        }
    }

    #[tool(
        name = "delete_definition",
        description = "Removes one definition by its `id`. A metric a widget still draws or a composite still combines, or a widget a dashboard still holds, is kept and its dependents named — remove those first."
    )]
    async fn delete_definition(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(IdRequest { kind, id }): Parameters<IdRequest>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let parsed = match parse_id(kind, &id) {
            Ok(parsed) => parsed,
            Err(refusal) => return refusal,
        };

        match self
            .view(caller.tenant)
            .surfaces(caller)
            .delete(kind, &parsed)
            .await
        {
            Ok(()) => {
                self.audit_definition(
                    &parts,
                    caller,
                    Action::DefinitionDeleted,
                    kind,
                    &parsed,
                    json!({}),
                );
                CallToolResult::structured(json!({"deleted": id}))
            }
            Err(error) => tool_error(&error),
        }
    }

    #[tool(
        name = "run_metric",
        description = "Compiles a stored metric, named by its `id`, and runs it, returning its rows. Use it to answer a question from the data, and to confirm a metric produces the columns a widget will draw. Pass `range` to answer over one window, one row per bucket, with every bucket of a bounded window present when the buckets fit the `limit`, and `bucket: false` to answer it as a single total; a metric with no `time` answers every row and refuses a range. `reached_limit: true` says the rows reached the row limit, so the answer can lack rows."
    )]
    async fn run_metric(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(RunRequest { id, range, bucket }): Parameters<RunRequest>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let parsed = match parse_id(DefinitionKind::Metric, &id) {
            Ok(parsed) => parsed,
            Err(refusal) => return refusal,
        };

        let requested = match WindowRequest::parse(range.as_deref(), bucket) {
            Ok(requested) => requested,
            Err(error) => return refuse(&error.to_string()),
        };

        match self
            .view(caller.tenant)
            .metric_runs()
            .run(&parsed, &requested)
            .await
        {
            Ok(result) => match serde_json::to_value(RunResult {
                periods: None,
                ..result
            }) {
                Ok(value) => CallToolResult::structured(value),
                Err(error) => {
                    tracing::error!(%error, "a metric result could not be encoded");
                    refuse("the metric ran but its result could not be encoded")
                }
            },
            Err(error) => tool_error(&error),
        }
    }

    #[tool(
        name = "put_dataset",
        description = "Declares a dataset, or replaces the declaration of one that stands: {\"title\": \"Commits\", \"fields\": [{\"name\": \"day\", \"path\": \"day\", \"type\": \"datetime\", \"default_clock\": true}, {\"name\": \"lines\", \"path\": \"lines\", \"type\": \"int\"}], \"row_identity\": [\"day\"]}. `type` is string, int, float, bool or datetime; `path` is where the value sits in a record, dot-separated. `default_clock` marks the date a window selects by. `row_identity` names the fields that make two records the same one; leave it out and every record stands alone. Optional per field: `role` (dimension, measurable, time), `description`, `absent_value`, `person` (email or id). A replacement that would change what a stored metric reads is refused and names the metric. Store records with put_records, up to 100 per call; for more, send them over HTTP as `POST /api/v3/v1/raw-data/batch?dataset=<name>` with a personal API token that holds the v3:data-write scope."
    )]
    async fn put_dataset(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<PutRequest>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        if !writes_data(&parts) {
            return refuse(
                "a personal API token declares a dataset only with the v3:data-write scope",
            );
        }

        let name = match parse_name(&request.name) {
            Ok(name) => name,
            Err(refusal) => return refusal,
        };

        tracing::info!(person = %caller.person, dataset = name.as_str(), "declaring a dataset over MCP");

        match self
            .view(caller.tenant)
            .dataset_lifecycle()
            .declare(&name, &request.body)
            .await
        {
            Ok(stored) => {
                self.audit(&parts, caller).emit(
                    Action::DatasetSaved,
                    Target::new(DATASET, name.as_str()),
                    json!({}),
                );
                CallToolResult::structured(json!({
                    "name": request.name,
                    "declaration": stored,
                }))
            }
            Err(error) => change_refusal(error),
        }
    }

    #[tool(
        name = "list_datasets",
        description = "Every dataset this server can read, with what each of its fields holds and which records count as one. Call this before writing a metric, so the metric names a dataset and fields that exist."
    )]
    async fn list_datasets(&self, Extension(parts): Extension<Parts>) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let described = self
            .view(caller.tenant)
            .assistant()
            .described_datasets()
            .await;

        CallToolResult::structured(json!({ "datasets": described }))
    }

    #[tool(
        name = "list_tables",
        description = "Every warehouse table a metric may read, as `database` and `table` with the layer it belongs to: silver is cleaned per-source models, gold is the published metrics, identity is who people are. Only tables with an `insight_tenant_id` column are listed; bronze, staging and the system databases are not. Columns are not listed here; call describe_tables for the tables you mean to query. The tables datasets keep their records in are not listed, since a dataset is read by name through list_datasets."
    )]
    async fn list_tables(
        &self,
        Parameters(TablesRequest { database }): Parameters<TablesRequest>,
    ) -> CallToolResult {
        let wanted = database.unwrap_or_default();
        let wanted = wanted.trim();
        let tables = match self.state.catalog().tables().await {
            Ok(tables) => tables,
            Err(error) => return catalog_error(&error),
        };

        let listed: Vec<Value> = tables
            .iter()
            .filter(|schema| wanted.is_empty() || schema.database == wanted)
            .map(table_entry)
            .collect();

        CallToolResult::structured(json!({ "total": listed.len(), "tables": listed }))
    }

    #[tool(
        name = "describe_tables",
        description = "The columns of the named warehouse tables, each with its type, and the engine holding the table; a replacing engine is read through FINAL without the metric saying so. Name a table as `database.table`, at most 20 at a time. A name the warehouse does not hold is reported under `unknown` rather than left out."
    )]
    async fn describe_tables(
        &self,
        Parameters(DescribeTablesRequest { tables }): Parameters<DescribeTablesRequest>,
    ) -> CallToolResult {
        if tables.is_empty() {
            return refuse("name at least one table as `database.table`");
        }
        if tables.len() > DESCRIBE_LIMIT {
            return refuse(&format!(
                "describe at most {DESCRIBE_LIMIT} tables at a time; {} were named",
                tables.len()
            ));
        }
        let described = match self.state.catalog().describe(&tables).await {
            Ok(described) => described,
            Err(error) => return catalog_error(&error),
        };

        let unknown: Vec<&String> = tables
            .iter()
            .filter(|name| !described.iter().any(|schema| schema.is_named(name)))
            .collect();
        let shown: Vec<Value> = described.iter().map(table_description).collect();

        CallToolResult::structured(json!({ "tables": shown, "unknown": unknown }))
    }
}

fn table_entry(schema: &TableSchema) -> Value {
    json!({
        "database": schema.database,
        "table": schema.table,
        "layer": schema.layer.name(),
    })
}

fn table_description(schema: &TableSchema) -> Value {
    let columns: Vec<Value> = schema
        .columns
        .iter()
        .map(|column| json!({ "name": column.name, "type": column.kind }))
        .collect();

    json!({
        "database": schema.database,
        "table": schema.table,
        "layer": schema.layer.name(),
        "engine": schema.engine,
        "columns": columns,
    })
}

#[tool_router(router = personal_tool_router)]
impl CustomSurfaces {
    #[tool(
        name = "make_metric_personal",
        description = "Makes a stored metric personal, so the Metrics page can show one value per person. The metric must group by one person field and aggregate one numeric value: a person field that carries a person handle (a dataset field declared with `person`, or a table field with `person`), read without `agg` and named in `group_by`; and one numeric field read with `agg` (or `divide`) as the value. The metric needs a time source (`time`, or a dataset default clock), because values are read over a window. `settings` holds `person_field` (the `as_name` of the person field), `value_field` (the `as_name` of the value field), `unit` (a label such as \"lines\", or null), `format` (number, percent, duration or currency), `direction` (higher_is_better, lower_is_better or neutral) and `description` (what the value means, in words people read). The optional `record_columns` lists the columns of the records dialog in order, such as [{\"key\": \"title\", \"column\": \"summary\", \"type\": \"string\", \"label\": \"Title\"}]. Each entry has a `key` (letters, digits or underscore, used once, not `time`, not `ref` and not starting with `__`), one `column` of the metric's table or one `field` of its dataset, a `type` (string, int or float) and a `label` (1 to 64 characters on one line). With the list, the dialog shows the reference of each record as \"Ref\" when its table has one, then these columns, then the record date as \"Date\". An empty list [] shows only the reference and the date. Without the list, it shows the time and the fields of the metric. Each call replaces all the settings. Settings that do not fit the metric are refused with the reason and nothing is saved. On success the settings are saved and the metric runs over P30D: answers `calculation` (sum, count, count_distinct, avg, min, max, percentile, ratio or percent) and `people_with_values`, the number of people with a value in that run. If that run fails, the settings stay and `run_error` says why. Nobody sees the metric until share_metric grants it."
    )]
    async fn make_metric_personal(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(PersonalRequest { metric, settings }): Parameters<PersonalRequest>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let parsed = match parse_id(DefinitionKind::Metric, &metric) {
            Ok(parsed) => parsed,
            Err(refusal) => return refusal,
        };

        let calculation = match self.checked_settings(&caller, &parsed, &settings).await {
            Ok(calculation) => calculation,
            Err(refusal) => return refusal,
        };

        match self
            .view(caller.tenant)
            .store()
            .set_personal(&parsed, Some(&settings))
            .await
        {
            Ok(true) => self.audit_personal(&parts, caller, &parsed, true),
            Ok(false) => return refuse(&format!("metric `{metric}` was not found")),
            Err(error) => return tool_error(&CustomError::Store(error)),
        }

        let requested = match WindowRequest::parse(Some("P30D"), Some(false)) {
            Ok(requested) => requested,
            Err(error) => return refuse(&error.to_string()),
        };

        match self
            .view(caller.tenant)
            .metric_runs()
            .run(&parsed, &requested)
            .await
        {
            Ok(result) => CallToolResult::structured(json!({
                "calculation": calculation,
                "people_with_values": people_with_values(&result, &settings),
            })),
            Err(error) => CallToolResult::structured(json!({
                "calculation": calculation,
                "run_error": error_text(&error),
            })),
        }
    }

    #[tool(
        name = "make_metric_not_personal",
        description = "Removes the personal settings from a stored metric, named by its id, so the Metrics page stops showing it. The metric itself and its grants stay; a grant matters only while the metric is personal."
    )]
    async fn make_metric_not_personal(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(MetricRequest { metric }): Parameters<MetricRequest>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let parsed = match parse_id(DefinitionKind::Metric, &metric) {
            Ok(parsed) => parsed,
            Err(refusal) => return refusal,
        };

        match self
            .view(caller.tenant)
            .store()
            .set_personal(&parsed, None)
            .await
        {
            Ok(true) => {
                self.audit_personal(&parts, caller, &parsed, false);
                CallToolResult::structured(json!({"metric": metric, "personal": false}))
            }
            Ok(false) => refuse(&format!("metric `{metric}` was not found")),
            Err(error) => tool_error(&CustomError::Store(error)),
        }
    }

    #[tool(
        name = "share_metric",
        description = "Lets a person, or everyone, see a personal metric on the Metrics page. `metric` is the metric's id; `grantee` is a person id (a UUID) or `everyone`. A metric is shared at the viewer level only. Make the metric personal with make_metric_personal first; sharing a metric that is not personal shows nobody anything. A person the directory does not know is refused."
    )]
    async fn share_metric(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(GranteeRequest { metric, grantee }): Parameters<GranteeRequest>,
    ) -> CallToolResult {
        let (caller, parsed, grantee) = match grant_of(&parts, &metric, &grantee) {
            Ok(found) => found,
            Err(refusal) => return refusal,
        };
        let view = self.view(caller.tenant);
        let directory = WarehousePersons(view.metrics());

        match Sharing::new(view.store(), &directory, caller)
            .grant(Shared::Metric(&parsed), grantee, Level::Viewer)
            .await
        {
            Ok(()) => {
                self.audit(&parts, caller).emit(
                    Action::GrantSaved,
                    Target::new(METRIC, parsed.as_str()),
                    json!({ "grantee": grantee.to_string(), "level": Level::Viewer.as_str() }),
                );
                CallToolResult::structured(json!({
                    "metric": metric,
                    "grantee": grantee.to_string(),
                    "level": Level::Viewer.as_str(),
                }))
            }
            Err(error) => sharing_refusal(&error),
        }
    }

    #[tool(
        name = "unshare_metric",
        description = "Withdraws a grant on a metric. `metric` is the metric's id; `grantee` is a person id (a UUID) or `everyone`, as share_metric took it."
    )]
    async fn unshare_metric(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(GranteeRequest { metric, grantee }): Parameters<GranteeRequest>,
    ) -> CallToolResult {
        let (caller, parsed, grantee) = match grant_of(&parts, &metric, &grantee) {
            Ok(found) => found,
            Err(refusal) => return refusal,
        };
        let view = self.view(caller.tenant);
        let directory = WarehousePersons(view.metrics());

        match Sharing::new(view.store(), &directory, caller)
            .withdraw(Shared::Metric(&parsed), grantee)
            .await
        {
            Ok(()) => {
                self.audit(&parts, caller).emit(
                    Action::GrantDeleted,
                    Target::new(METRIC, parsed.as_str()),
                    json!({ "grantee": grantee.to_string() }),
                );
                CallToolResult::structured(json!({
                    "metric": metric,
                    "grantee": grantee.to_string(),
                    "withdrawn": true,
                }))
            }
            Err(error) => sharing_refusal(&error),
        }
    }

    #[tool(
        name = "list_metric_grants",
        description = "Lists who a metric is shared with: each grant's `grantee` (a person id or `everyone`), `granted_by` (the person who granted it) and `created_at`. `metric` is the metric's id."
    )]
    async fn list_metric_grants(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(MetricRequest { metric }): Parameters<MetricRequest>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let parsed = match parse_id(DefinitionKind::Metric, &metric) {
            Ok(parsed) => parsed,
            Err(refusal) => return refusal,
        };
        let view = self.view(caller.tenant);
        let directory = WarehousePersons(view.metrics());

        match Sharing::new(view.store(), &directory, caller)
            .list(Shared::Metric(&parsed))
            .await
        {
            Ok(grants) => CallToolResult::structured(json!({
                "grants": grants.iter().map(grant_json).collect::<Vec<_>>(),
            })),
            Err(error) => sharing_refusal(&error),
        }
    }
}

impl CustomSurfaces {
    async fn checked_settings(
        &self,
        caller: &Caller,
        id: &DefinitionId,
        settings: &PersonalSettings,
    ) -> Result<crate::v3::domain::personal::Calculation, CallToolResult> {
        let body = match self
            .view(caller.tenant)
            .store()
            .get(DefinitionKind::Metric, id)
            .await
        {
            Ok(Some(body)) => body,
            Ok(None) => return Err(refuse(&format!("metric `{}` was not found", id.as_str()))),
            Err(error) => return Err(tool_error(&CustomError::Store(error))),
        };
        let query: MetricQuery =
            serde_json::from_value(body).map_err(|error| tool_error(&CustomError::Body(error)))?;
        let declaration = self
            .view(caller.tenant)
            .metric_runs()
            .declaration_of(&query)
            .await
            .map_err(|error| tool_error(&error))?;

        settings
            .check_timed(&query, declaration.as_ref())
            .map_err(|error| refuse(&error.to_string()))
    }

    fn audit_personal(&self, parts: &Parts, caller: Caller, metric: &DefinitionId, personal: bool) {
        let details = json!({ "personal": personal });
        self.audit_definition(
            parts,
            caller,
            Action::DefinitionUpdated,
            DefinitionKind::Metric,
            metric,
            details,
        );
    }

    fn audit_entry(
        &self,
        parts: &Parts,
        caller: Caller,
        action: Action,
        folder: FolderId,
        dashboard: &DefinitionId,
    ) {
        self.audit(parts, caller).emit(
            action,
            Target::new(FOLDER, folder.to_string()),
            json!({ "dashboard_id": dashboard.as_str() }),
        );
    }

    fn audit_person_role(
        &self,
        parts: &Parts,
        caller: Caller,
        action: Action,
        person: PersonId,
        details: Value,
    ) {
        self.audit(parts, caller).emit(
            action,
            Target::new(PERSON_ROLE, person.to_string()),
            details,
        );
    }
}

fn grant_of(
    parts: &Parts,
    metric: &str,
    grantee: &str,
) -> Result<(Caller, DefinitionId, Grantee), CallToolResult> {
    let caller = subject(parts)?;
    let parsed = parse_id(DefinitionKind::Metric, metric)?;
    let grantee =
        Grantee::parse(grantee).ok_or_else(|| refuse("a grantee is a person id or `everyone`"))?;

    Ok((caller, parsed, grantee))
}

struct WarehousePersons<'a>(&'a MetricRunner);

#[async_trait::async_trait]
impl Directory for WarehousePersons<'_> {
    async fn holds_admin(&self, _person: PersonId) -> Result<bool, AdministratorsError> {
        Err(no_administrators())
    }

    async fn current(&self) -> Result<Vec<PersonId>, AdministratorsError> {
        Err(no_administrators())
    }

    async fn knows(&self, person: PersonId) -> Result<bool, AdministratorsError> {
        self.0
            .holds_person(person)
            .await
            .map_err(|error| AdministratorsError::Unavailable(error.to_string()))
    }
}

fn no_administrators() -> AdministratorsError {
    AdministratorsError::Unavailable("the MCP tools read no administrators".to_owned())
}

fn grant_json(grant: &Grant) -> Value {
    json!({
        "grantee": grant.grantee.to_string(),
        "granted_by": grant.granted_by.to_string(),
        "created_at": grant.created_at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    })
}

fn sharing_refusal(error: &SharingError) -> CallToolResult {
    match error {
        SharingError::Administrators(_) | SharingError::Store(_) => {
            tracing::error!(%error, "an MCP metric sharing call failed");
            refuse("the request could not be completed")
        }
        _ => refuse(&error.to_string()),
    }
}

fn people_with_values(result: &RunResult, settings: &PersonalSettings) -> usize {
    let position = |name: &str| result.columns.iter().position(|column| column == name);
    let (Some(person), Some(value)) = (
        position(&settings.person_field),
        position(&settings.value_field),
    ) else {
        return 0;
    };

    result
        .rows
        .iter()
        .filter(|row| row.get(value).is_some_and(|cell| !cell.is_null()))
        .filter_map(|row| row.get(person).filter(|cell| !cell.is_null()))
        .collect::<std::collections::HashSet<_>>()
        .len()
}

fn catalog_error(error: &CatalogError) -> CallToolResult {
    match error {
        CatalogError::Timeout => refuse(&error.to_string()),
        CatalogError::ClickHouse(source) => {
            tracing::error!(error = %source, "the warehouse catalogue could not be read");
            refuse("the warehouse catalogue could not be read")
        }
    }
}

#[tool_router(router = alert_tool_router)]
impl CustomSurfaces {
    #[tool(
        name = "list_alerts",
        description = "Lists the stored alerts by id and name, one page at a time, or the ones whose name or metric matches `query`. Answers `total`: when it exceeds the page, ask again with `offset`."
    )]
    async fn list_alerts(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<super::alerts::ListAlertsRequest>,
    ) -> CallToolResult {
        self.alerts_list(&parts, request).await
    }

    #[tool(
        name = "preview_alert",
        description = "Checks a metric, window and condition as an alert would right now, without saving anything: answers `breach`, `no_breach` or `unknown` with the reason, and the rows that matched. Takes the same `condition` create_alert does; a refusal names the path of what is wrong."
    )]
    async fn preview_alert(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<super::alerts::PreviewAlertRequest>,
    ) -> CallToolResult {
        self.alerts_preview(&parts, request).await
    }

    #[tool(
        name = "get_alert",
        description = "Reads one alert by id: its rule, its revision, and what its latest check found. The revision is what update_alert and set_alert_enabled expect."
    )]
    async fn get_alert(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<super::alerts::AlertIdRequest>,
    ) -> CallToolResult {
        self.alerts_get(&parts, request).await
    }

    #[tool(
        name = "create_alert",
        description = "Creates an alert and answers its id. A rule has a name people read, the id of a stored metric, a condition, how often to check in seconds, and a configured destination from list_alert_destinations; `range` runs the metric over a window as run_metric does. The condition names which rows must pass (`rows`: `one`, `any`, `all`, `none`, or `{\"count\": {\"op\": \">\", \"value\": 3}}`) and the test each row takes (`where`): a test `{\"column\", \"op\", \"value\"}` on a result column by its `as_name`, or a group `{\"all\": [...]}`, `{\"any\": [...]}`, `{\"not\": ...}`. Example: `{\"rows\": \"any\", \"where\": {\"all\": [{\"column\": \"open\", \"op\": \">\", \"value\": 10}, {\"column\": \"team\", \"op\": \"in\", \"value\": [\"core\", \"infra\"]}]}}`. Operators depend on what the column holds, and a refusal names the path of what is wrong. A test on a cell it cannot read makes the check unknown, never a breach. A notification is owed on the first check that meets the condition and again only after a check has seen it clear."
    )]
    async fn create_alert(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<super::alerts::CreateAlertRequest>,
    ) -> CallToolResult {
        self.alerts_create(&parts, request).await
    }

    #[tool(
        name = "update_alert",
        description = "Replaces an alert's whole rule, its condition included, at the revision get_alert answered; a rule that has moved on is refused. Replacing resets what its checks found, so the next breach is notified again. Leave `enabled` out to keep it as it is."
    )]
    async fn update_alert(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<super::alerts::UpdateAlertRequest>,
    ) -> CallToolResult {
        self.alerts_update(&parts, request).await
    }

    #[tool(
        name = "set_alert_enabled",
        description = "Turns an alert's checks on or off at the revision it is at. Turning it off withdraws the notifications it has not sent; either resets what its checks found. Turning on is refused while the alert's destination is no longer configured."
    )]
    async fn set_alert_enabled(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<super::alerts::SetAlertEnabledRequest>,
    ) -> CallToolResult {
        self.alerts_set_enabled(&parts, request).await
    }

    #[tool(
        name = "delete_alert",
        description = "Removes an alert by id, with its schedule and every notification recorded for it."
    )]
    async fn delete_alert(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<super::alerts::AlertIdRequest>,
    ) -> CallToolResult {
        self.alerts_delete(&parts, request).await
    }

    #[tool(
        name = "list_alert_notifications",
        description = "The notifications an alert's checks have owed, newest first, each with the condition it was owed under, the rows the check saw that met it, and whether it is still pending."
    )]
    async fn list_alert_notifications(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<super::alerts::AlertNotificationsRequest>,
    ) -> CallToolResult {
        self.alerts_notifications(&parts, request).await
    }

    #[tool(
        name = "list_alert_destinations",
        description = "The destinations an alert may send to, by name, with the provider behind each. Call this before create_alert."
    )]
    async fn list_alert_destinations(&self, Extension(parts): Extension<Parts>) -> CallToolResult {
        self.alerts_destinations(&parts)
    }
}

const INSTRUCTIONS: &str = "Author the metrics, widgets and dashboards the portal reads. Call \
     list_datasets and list_tables to learn what data exists, describe_tables for \
     the columns of the tables you mean to query, put_metric to define a query over \
     one warehouse table or one dataset, run_metric to see the rows it yields, then \
     put_widget to draw those rows and put_dashboard to hold the widgets. Metrics, \
     widgets and dashboards are addressed by the id a put answers; their name is a \
     label, and two may share one. A metric names a `table` and its columns, or a \
     dataset and its declared fields; a widget names its metric by id and the \
     metric's columns by their as_name; a dashboard names its widgets by id; and a \
     definition still in use \
     cannot be deleted until its dependents are. put_dataset declares a dataset for \
     metrics to read; put_records stores up to 100 of its records in one call, and \
     `POST /api/v3/v1/raw-data/batch?dataset=<name>` over HTTP takes more. \
     Dashboards sit in folders: list_folders shows \
     them, create_folder makes one, and add_to_folder and remove_from_folder put a \
     dashboard in one or take it out. Dashboards also carry tags: list_tags shows them, and \
     set_dashboard_tags replaces a dashboard's set. create_alert watches the rows a metric \
     produces and owes a notification when they meet a condition; \
     list_alert_destinations names where one may go.";

impl ToolSet for CustomSurfaces {
    fn admits(&self, grant: &TokenGrant) -> bool {
        grant.is_administrator() && grant.holds(AUTHOR_SCOPE)
    }

    fn resource(&self) -> insight_mcp::Resource {
        insight_mcp::V3
    }

    fn tools(&self) -> Vec<Tool> {
        self.tool_router.list_all()
    }

    fn instructions(&self) -> &'static str {
        INSTRUCTIONS
    }

    fn call(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> BoxFuture<'_, Result<CallToolResponse, ErrorData>> {
        Box::pin(
            self.tool_router
                .call(ToolCallContext::new(self, request, context)),
        )
    }
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct NoWindow {}

#[tool_router(router = scoring_tool_router)]
impl CustomSurfaces {
    #[tool(
        name = "get_scoring_config",
        description = "Reads the formula of one role. Pass role_id. Pass version to read one saved version. The formula names pillars and metrics. A metric source is a built-in metric key or a personal metric id. better is more or less. A metric can state no_value as zero or not_applicable. When the formula does not state it, the run reads the calculation. A sum or a distinct count is zero. A ratio, a median, a percentile or a stddev is not_applicable. Where better is less and the formula does not state no_value, a built-in zero metric is not_applicable for a person whose metric source has no row in the window. A personal Sum, Count or CountDistinct is zero. A personal Avg, Min, Max, Percentile, Ratio or Percent is not_applicable. A stored formula with no no_value field is not stated. An unknown no_value value is refused. Pillar weights sum to 100. Metric weights inside a pillar sum to 100. Bands cover 0 to 100 with no gap. When no version is saved, the answer is the built-in formula for the IC role or the Manager role, and saved is false. Only an administrator can call this."
    )]
    async fn get_scoring_config(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<VersionRequest>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let stored = match request.version {
            Some(version) => {
                self.view(caller.tenant)
                    .scoring()
                    .config(request.role_id, version)
                    .await
            }
            None => {
                self.view(caller.tenant)
                    .scoring()
                    .latest_config(request.role_id)
                    .await
            }
        };
        match stored {
            Ok(Some(config)) => CallToolResult::structured(json!({
                "version": config.version,
                "saved": true,
                "created_by": config.created_by,
                "config": config.document,
            })),
            Ok(None) if request.version.is_some() => {
                refuse("that scoring config version was not found")
            }
            Ok(None) => {
                let config = if request.role_id == crate::v3::domain::scoring::IC_ROLE_ID
                    || request.role_id == crate::v3::domain::scoring::MANAGER_ROLE_ID
                {
                    json!(formula_for_role(request.role_id))
                } else {
                    serde_json::Value::Null
                };
                CallToolResult::structured(json!({
                    "version": null,
                    "saved": false,
                    "config": config,
                }))
            }
            Err(error) => {
                tracing::error!(%error, "the scoring config could not be read");
                refuse("the request could not be completed")
            }
        }
    }

    #[tool(
        name = "set_scoring_config",
        description = "Saves a new formula version for one role and leaves every older version unchanged. Pass role_id. Pillar weights sum to 100. Metric weights inside a pillar sum to 100. A metric source is {\"kind\":\"builtin\",\"metric_key\":\"tasks.closed_task\"} or {\"kind\":\"personal\",\"metric_id\":\"<id>\"}. A personal metric must be shared with everyone. better is more or less. A metric can state no_value as zero or not_applicable. When the formula does not state it, the run reads the calculation. A sum or a distinct count is zero. A ratio, a median, a percentile or a stddev is not_applicable. Where better is less and the formula does not state no_value, a built-in zero metric is not_applicable for a person whose metric source has no row in the window. A personal Sum, Count or CountDistinct is zero. A personal Avg, Min, Max, Percentile, Ratio or Percent is not_applicable. A stored formula with no no_value field is not stated. An unknown no_value value is refused. Bands are contiguous and cover 0 to 100. The first band starts at 0. The last band ends at 100. Optional expected_version is the version you read. A different current version is refused. Only an administrator can call this."
    )]
    async fn set_scoring_config(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<SaveScoringConfig>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        match crate::v3::api::scoring::store_config(
            &self.state,
            &caller,
            request.role_id,
            request.config,
            request.expected_version,
        )
        .await
        {
            Ok(version) => {
                crate::v3::api::scoring::audit_config(
                    &self.audit(&parts, caller),
                    request.role_id,
                    version,
                );
                CallToolResult::structured(json!({ "version": version }))
            }
            Err(error) => refuse(&error.to_string()),
        }
    }

    #[tool(
        name = "delete_role",
        description = "Deletes one role. A person who had it as the main role then has no main role, so the rule does not assign a role at the next calculation. A person who had it as an additional role loses that role. The rule drops every case and the default that named the role. Only an administrator can call this."
    )]
    async fn delete_role(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(role): Parameters<RoleId>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let on = chrono::Utc::now().date_naive();
        match self
            .view(caller.tenant)
            .scoring()
            .delete_role(role.role_id, on)
            .await
        {
            Ok(()) => {
                self.audit(&parts, caller).emit(
                    Action::ScoringRoleDeleted,
                    Target::new(SCORING_ROLE, role.role_id.to_string()),
                    json!({}),
                );
                CallToolResult::structured(json!({ "deleted": true }))
            }
            Err(error) => {
                tracing::error!(%error, "the role could not be deleted");
                refuse("the request could not be completed")
            }
        }
    }

    #[tool(
        name = "list_scoring_configs",
        description = "Lists saved formula versions of one role, newest first. Pass role_id. Each version stays as it was saved. Only an administrator can call this."
    )]
    async fn list_scoring_configs(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(role): Parameters<RoleId>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        match self
            .view(caller.tenant)
            .scoring()
            .list_configs(role.role_id)
            .await
        {
            Ok(configs) => CallToolResult::structured(json!({
                "versions": configs.iter().map(|config| json!({
                    "version": config.version,
                    "created_by": config.created_by,
                })).collect::<Vec<_>>(),
            })),
            Err(error) => {
                tracing::error!(%error, "the scoring config versions could not be listed");
                refuse("the request could not be completed")
            }
        }
    }

    #[tool(
        name = "recalculate_scores",
        description = "Calculates one scoring run for every role that has a formula and stores it. The run reads the configured window, 90 days by default, and a window of the same length before it. This tool takes no window and no role. A run with nobody scored is still stored. Only an administrator can call this."
    )]
    async fn recalculate_scores(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(request): Parameters<NoWindow>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let _ = request;
        match crate::v3::api::scoring::run_calculation(&self.state, caller).await {
            Ok(body) => {
                crate::v3::api::scoring::audit_run(&self.audit(&parts, caller), &body);
                CallToolResult::structured(body)
            }
            Err(error) => refuse(&error.to_string()),
        }
    }

    #[tool(
        name = "list_roles",
        description = "Lists every role, with its id, its name and its formula id. A role with no formula is not scored. Only an administrator can call this."
    )]
    async fn list_roles(&self, Extension(parts): Extension<Parts>) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        match self.view(caller.tenant).scoring().list_roles().await {
            Ok(roles) => CallToolResult::structured(json!({
                "roles": roles.iter().map(|role| json!({
                    "id": role.id,
                    "name": role.name,
                    "formula_id": role.formula_id,
                })).collect::<Vec<_>>(),
            })),
            Err(error) => scoring_refusal(&error),
        }
    }

    #[tool(
        name = "create_role",
        description = "Creates a role. The name is unique, ignoring case, and is 1 to 80 characters. A new role has no formula until set_scoring_config saves one. Only an administrator can call this."
    )]
    async fn create_role(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(role): Parameters<RoleName>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        match self
            .view(caller.tenant)
            .scoring()
            .create_role(&role.name)
            .await
        {
            Ok(created) => {
                self.audit_role(&parts, caller, Action::ScoringRoleCreated, &created);
                CallToolResult::structured(json!({
                    "id": created.id,
                    "name": created.name,
                }))
            }
            Err(error) => scoring_refusal(&error),
        }
    }

    #[tool(
        name = "update_role",
        description = "Changes a role. Pass role_id. name is optional and stays unique, ignoring case. Set replace_formula true to set formula_id, or to clear it when formula_id is null. formula_id is the id of a formula that set_scoring_config saved for this role; another value is refused. A scoring run uses the latest saved version of that formula. Omit replace_formula and the formula stays. The people who hold the role keep it. Only an administrator can call this."
    )]
    async fn update_role(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(role): Parameters<RoleRename>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let link = if role.replace_formula {
            crate::v3::store::scoring_catalog::FormulaLink::Set(role.formula_id)
        } else {
            crate::v3::store::scoring_catalog::FormulaLink::Unchanged
        };
        match self
            .view(caller.tenant)
            .scoring()
            .update_role(role.role_id, role.name.as_deref(), link)
            .await
        {
            Ok(updated) => {
                self.audit_role(&parts, caller, Action::ScoringRoleUpdated, &updated);
                CallToolResult::structured(json!({
                    "id": updated.id,
                    "name": updated.name,
                }))
            }
            Err(error) => scoring_refusal(&error),
        }
    }

    #[tool(
        name = "get_main_role_rule",
        description = "Reads the rule that assigns a main role. An administrator value wins. Then the first case whose regex matches the named field, ignoring case. Then the default role. A person with no match and no default has no main role. Only an administrator can call this."
    )]
    async fn get_main_role_rule(&self, Extension(parts): Extension<Parts>) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        match self.view(caller.tenant).scoring().rule().await {
            Ok(rule) => CallToolResult::structured(rule_json(&rule)),
            Err(error) => scoring_refusal(&error),
        }
    }

    #[tool(
        name = "set_main_role_rule",
        description = "Saves the rule that assigns a main role. An empty regex is refused. An invalid regex is refused. The search is case-insensitive and is not a full match. No field means the cases are not read. The default role is used when no case matches. Only an administrator can call this."
    )]
    async fn set_main_role_rule(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(body): Parameters<RuleBody>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let current = match self.view(caller.tenant).scoring().rule().await {
            Ok(rule) => rule,
            Err(error) => return scoring_refusal(&error),
        };
        let mut rule = crate::v3::domain::scoring::roles::MainRoleRule {
            id: current.id,
            source: body.source,
            field: body.field,
            cases: body
                .cases
                .into_iter()
                .map(|case| crate::v3::domain::scoring::roles::RoleCase {
                    regex: case.regex,
                    role_id: case.role_id,
                })
                .collect(),
            default_role_id: body.default_role_id,
        };
        if let Err(error) = crate::v3::domain::scoring::roles::normalize_rule(&mut rule) {
            return refuse(&error.to_string());
        }
        match self.view(caller.tenant).scoring().save_rule(&rule).await {
            Ok(()) => {
                self.audit(&parts, caller).emit(
                    Action::ScoringRuleSaved,
                    Target::new(SCORING_CONFIG, MAIN_ROLE_RULE),
                    rule_json(&rule),
                );
                CallToolResult::structured(rule_json(&rule))
            }
            Err(error) => scoring_refusal(&error),
        }
    }

    #[tool(
        name = "set_person_main_role",
        description = "Sets one person's main role. An administrator value wins over the rule and the default. The open main row closes and a new row opens. If the person already holds that role as main, the row stays and only its source changes to administrator. A null role_id is an administrator choice of no main role. It does not send the person back to the rule; call clear_person_main_role for that. If no scoring run was published, the first main row has no start date. Only an administrator can call this."
    )]
    async fn set_person_main_role(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(body): Parameters<PersonMain>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let person = match role_person(&body.person_id) {
            Ok(person) => person,
            Err(refusal) => return refusal,
        };
        let on = chrono::Utc::now().date_naive();
        match self
            .view(caller.tenant)
            .scoring()
            .set_main(&person.to_string(), body.role_id, on)
            .await
        {
            Ok(()) => {
                let details = json!({ "role_id": body.role_id, "main": true });
                self.audit_person_role(
                    &parts,
                    caller,
                    Action::ScoringPersonRoleSaved,
                    person,
                    details,
                );
                CallToolResult::structured(json!({ "saved": true }))
            }
            Err(error) => scoring_refusal(&error),
        }
    }

    #[tool(
        name = "list_person_roles",
        description = "Lists every role row of one person, open and closed: the role id and name, the kind (main or additional), the source (admin, rule or default), valid_from and valid_to. A row with no role is an administrator choice of no main role. Only an administrator can call this."
    )]
    async fn list_person_roles(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(body): Parameters<PersonRef>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let person = match role_person(&body.person_id) {
            Ok(person) => person,
            Err(refusal) => return refusal,
        };
        let person_id = person.to_string();
        let view = self.view(caller.tenant);
        let (rows, roles) = match tokio::try_join!(
            view.scoring().person_assignments(&person_id),
            view.scoring().list_roles()
        ) {
            Ok(read) => read,
            Err(error) => return scoring_refusal(&error),
        };
        let rows = rows
            .iter()
            .map(|row| {
                let name = row
                    .role_id
                    .and_then(|id| roles.iter().find(|role| role.id == id))
                    .map(|role| role.name.as_str());
                json!({
                    "role_id": row.role_id,
                    "role_name": name,
                    "kind": row.kind,
                    "source": row.source,
                    "valid_from": row.valid_from,
                    "valid_to": row.valid_to,
                })
            })
            .collect::<Vec<_>>();
        CallToolResult::structured(json!({ "rows": rows }))
    }

    #[tool(
        name = "clear_person_main_role",
        description = "Sends one person back to the main role rule. The open administrator main row stays open with its role and start date, and its source changes to rule. The next scoring run applies the rule: the same role keeps the row, and another role closes it and opens a new row. If the open main row is not an administrator row, nothing changes and the answer says so. Only an administrator can call this."
    )]
    async fn clear_person_main_role(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(body): Parameters<PersonRef>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let person = match role_person(&body.person_id) {
            Ok(person) => person,
            Err(refusal) => return refusal,
        };
        match self
            .view(caller.tenant)
            .scoring()
            .clear_main(&person.to_string())
            .await
        {
            Ok(true) => {
                let details = json!({ "main": true });
                self.audit_person_role(
                    &parts,
                    caller,
                    Action::ScoringPersonRoleDeleted,
                    person,
                    details,
                );
                CallToolResult::structured(json!({ "cleared": true }))
            }
            Ok(false) => CallToolResult::structured(json!({
                "cleared": false,
                "reason": "the person has no open administrator main row",
            })),
            Err(error) => scoring_refusal(&error),
        }
    }

    #[tool(
        name = "add_person_additional_role",
        description = "Gives one person an additional role. The person keeps their main role. A person is a peer of a role when they have a main role and they hold that role as main or additional. A second add of the same open role does nothing. Only an administrator can call this."
    )]
    async fn add_person_additional_role(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(body): Parameters<PersonRoleLink>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let person = match role_person(&body.person_id) {
            Ok(person) => person,
            Err(refusal) => return refusal,
        };
        let on = chrono::Utc::now().date_naive();
        match self
            .view(caller.tenant)
            .scoring()
            .add_additional(&person.to_string(), body.role_id, on)
            .await
        {
            Ok(()) => {
                let details = json!({ "role_id": body.role_id, "main": false });
                self.audit_person_role(
                    &parts,
                    caller,
                    Action::ScoringPersonRoleSaved,
                    person,
                    details,
                );
                CallToolResult::structured(json!({ "saved": true }))
            }
            Err(error) => scoring_refusal(&error),
        }
    }

    #[tool(
        name = "remove_person_additional_role",
        description = "Closes one person's additional role. The main role stays. The person is no longer a peer of that role unless it is their main role. Only an administrator can call this."
    )]
    async fn remove_person_additional_role(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(body): Parameters<PersonRoleLink>,
    ) -> CallToolResult {
        let caller = match subject(&parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let person = match role_person(&body.person_id) {
            Ok(person) => person,
            Err(refusal) => return refusal,
        };
        let on = chrono::Utc::now().date_naive();
        match self
            .view(caller.tenant)
            .scoring()
            .remove_additional(&person.to_string(), body.role_id, on)
            .await
        {
            Ok(()) => {
                let details = json!({ "role_id": body.role_id, "main": false });
                self.audit_person_role(
                    &parts,
                    caller,
                    Action::ScoringPersonRoleDeleted,
                    person,
                    details,
                );
                CallToolResult::structured(json!({ "saved": true }))
            }
            Err(error) => scoring_refusal(&error),
        }
    }
}

#[derive(Debug, JsonSchema)]
struct SaveScoringConfig {
    /// The role this formula belongs to.
    role_id: uuid::Uuid,
    /// The version you last read. Omit it to append the next version.
    expected_version: Option<u64>,
    #[schemars(flatten)]
    config: crate::v3::domain::scoring::Formula,
}

impl<'de> serde::Deserialize<'de> for SaveScoringConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let mut value = serde_json::Value::deserialize(deserializer)?;
        let expected_version = match value.get("expected_version") {
            None | Some(serde_json::Value::Null) => None,
            Some(version) => {
                Some(serde_json::from_value(version.clone()).map_err(serde::de::Error::custom)?)
            }
        };
        let role_id = match value.get("role_id") {
            Some(role) => serde_json::from_value(role.clone()).map_err(serde::de::Error::custom)?,
            None => {
                return Err(serde::de::Error::custom(
                    "role_id is the role this formula belongs to",
                ));
            }
        };
        if let Some(object) = value.as_object_mut() {
            object.remove("expected_version");
            object.remove("role_id");
        }
        let config = crate::v3::domain::scoring::Formula::deserialize(value)
            .map_err(serde::de::Error::custom)?;
        Ok(Self {
            role_id,
            expected_version,
            config,
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
struct RoleId {
    role_id: uuid::Uuid,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct VersionRequest {
    /// The role whose formula to read.
    role_id: uuid::Uuid,
    /// A config version. Omit it to read the latest.
    version: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct RoleName {
    /// The role name. It is unique, ignoring case.
    name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct RoleRename {
    role_id: uuid::Uuid,
    /// The new name. Omit it to keep the current name. It is unique, ignoring case.
    #[serde(default)]
    name: Option<String>,
    /// When true, `formula_id` replaces the role's formula. Null clears it.
    #[serde(default)]
    replace_formula: bool,
    #[serde(default)]
    formula_id: Option<uuid::Uuid>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct RuleCaseBody {
    /// A case-insensitive search. An empty or invalid pattern is refused.
    regex: String,
    role_id: uuid::Uuid,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct RuleBody {
    /// The profile source. Omit it to read every source.
    source: Option<String>,
    /// The profile field the cases read. Omit it and the cases are not read.
    field: Option<String>,
    cases: Vec<RuleCaseBody>,
    /// The role used when no case matches. Null leaves the person with no main role.
    default_role_id: Option<uuid::Uuid>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct PersonMain {
    person_id: String,
    /// Null is an administrator choice of no main role, not a return to the rule. An administrator value wins over the rule.
    role_id: Option<uuid::Uuid>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct PersonRef {
    /// The person whose role rows are read or changed.
    person_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct PersonRoleLink {
    person_id: String,
    role_id: uuid::Uuid,
}

impl CustomSurfaces {
    fn audit_role(
        &self,
        parts: &Parts,
        caller: Caller,
        action: Action,
        role: &crate::v3::store::scoring_catalog::RoleRecord,
    ) {
        self.audit(parts, caller).emit(
            action,
            Target::new(SCORING_ROLE, role.id.to_string()),
            json!({ "name": role.name, "formula_id": role.formula_id }),
        );
    }
}

fn formula_for_role(role_id: uuid::Uuid) -> crate::v3::domain::scoring::Formula {
    if role_id == crate::v3::domain::scoring::MANAGER_ROLE_ID {
        return crate::v3::domain::scoring::manager_formula();
    }
    crate::v3::domain::scoring::default_formula()
}

fn rule_json(rule: &crate::v3::domain::scoring::roles::MainRoleRule) -> serde_json::Value {
    json!({
        "id": rule.id,
        "source": rule.source,
        "field": rule.field,
        "cases": rule.cases.iter().map(|case| json!({
            "regex": case.regex,
            "role_id": case.role_id,
        })).collect::<Vec<_>>(),
        "default_role_id": rule.default_role_id,
    })
}

fn role_person(raw: &str) -> Result<PersonId, CallToolResult> {
    PersonId::parse(raw).ok_or_else(|| refuse("person_id is not a person id"))
}

fn scoring_refusal(error: &crate::v3::store::scoring::StoreError) -> CallToolResult {
    use crate::v3::store::scoring::StoreError;
    match error {
        StoreError::NameTaken => refuse("that role name is already taken"),
        StoreError::Missing => refuse("that role was not found"),
        StoreError::Invalid => refuse("the value is not valid"),
        StoreError::UnknownFormula => {
            refuse("formula_id is not the id of a formula saved for that role")
        }
        StoreError::Conflict => refuse("the formula changed since you read it"),
        StoreError::Failed => {
            tracing::error!("a scoring store call failed");
            refuse("the request could not be completed")
        }
    }
}

/// The administrator the verified token names, in the tenant the token names.
pub(super) fn subject(parts: &Parts) -> Result<Caller, CallToolResult> {
    let grant = parts
        .extensions
        .get::<TokenGrant>()
        .ok_or_else(|| refuse("only an administrator reaches the definitions"))?;
    let person = PersonId::parse(grant.subject())
        .ok_or_else(|| refuse("only an administrator reaches the definitions"))?;
    let tenant =
        TenantId::new(grant.tenant()).ok_or_else(|| refuse("the token names no tenant"))?;

    Ok(Caller::administrator(person, tenant))
}

pub(super) fn writes_data(parts: &Parts) -> bool {
    parts
        .extensions
        .get::<TokenGrant>()
        .is_some_and(|grant| may_write_data(grant.subject_type().as_str(), grant.scopes()))
}

fn entry_of(
    parts: &Parts,
    dashboard: &str,
    folder: &str,
) -> Result<(Caller, DefinitionId, FolderId), CallToolResult> {
    let caller = subject(parts)?;
    let parsed = parse_id(DefinitionKind::Dashboard, dashboard)?;
    let folder = FolderId::parse(folder).map_err(|error| folder_refusal(&error))?;

    Ok((caller, parsed, folder))
}

fn parse_name(raw: &str) -> Result<DefinitionId, CallToolResult> {
    DefinitionId::parse(raw).map_err(|error| refuse(&error.to_string()))
}

fn parse_id(kind: DefinitionKind, raw: &str) -> Result<DefinitionId, CallToolResult> {
    DefinitionId::parse(raw)
        .map_err(|_| refuse(&format!("{} `{raw}` was not found", kind.singular())))
}

fn written(id: &DefinitionId, name: &DefinitionLabel, created: bool) -> CallToolResult {
    CallToolResult::structured(json!({
        "id": id.as_str(),
        "name": name.as_str(),
        "created": created,
    }))
}

fn tool_error(error: &CustomError) -> CallToolResult {
    refuse(&error_text(error))
}

fn error_text(error: &CustomError) -> String {
    if error.is_about_the_caller() {
        return error.to_string();
    }

    tracing::error!(%error, "an MCP tool call failed");

    "the request could not be completed".to_owned()
}

fn folder_refusal(error: &FolderError) -> CallToolResult {
    if error.is_about_the_caller() {
        return refuse(&error.to_string());
    }

    tracing::error!(%error, "an MCP folder call failed");

    refuse("the request could not be completed")
}

fn tag_refusal(error: &TagError) -> CallToolResult {
    if error.is_about_the_caller() {
        return refuse(&error.to_string());
    }

    tracing::error!(%error, "an MCP tag call failed");

    refuse("the request could not be completed")
}

fn change_refusal(error: DatasetChangeError) -> CallToolResult {
    match error {
        DatasetChangeError::Invalid(violations) => refuse(&format!(
            "the declaration is not valid: {}",
            said(&violations)
        )),
        DatasetChangeError::WouldBreak(broken) => refuse(&format!(
            "the replacement would change what these metrics read: {}",
            broken
                .iter()
                .map(|one| format!("{}: {}", one.metric, one.why))
                .collect::<Vec<_>>()
                .join("; ")
        )),
        DatasetChangeError::Table(_)
        | DatasetChangeError::Store(_)
        | DatasetChangeError::Definitions(_) => {
            tracing::error!(%error, "an MCP dataset declaration failed");
            refuse("the request could not be completed")
        }
        about_the_caller @ (DatasetChangeError::NotFound
        | DatasetChangeError::StillRead(_)
        | DatasetChangeError::Unreadable(_)
        | DatasetChangeError::Refused(_)) => refuse(&about_the_caller.to_string()),
    }
}

pub(super) fn refuse(message: &str) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.to_owned())])
}
