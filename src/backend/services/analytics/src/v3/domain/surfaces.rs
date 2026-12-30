use std::collections::HashMap;

use serde_json::Value;
use thiserror::Error;

use crate::v3::domain::access::{
    Caller, DASHBOARD_NOT_EDITOR, DASHBOARD_NOT_OWNER, PersonId, Refused,
};
use crate::v3::domain::dashboards::{DashboardPage, DashboardQuery, Seen, Visibility, sight};
use crate::v3::domain::datasets::{self, Datasets};
use crate::v3::domain::definition::arriving::Arriving;
use crate::v3::domain::definition::{
    Change, Definition, DefinitionId, DefinitionKind, DefinitionLabel, DefinitionStoreError,
    LibraryEntry, LibraryKind, LibraryPage, ListedPage, Lookup as _, Page, StoredDefinition,
};
use crate::v3::domain::folders::DefinitionStore;
use crate::v3::domain::kinds::dashboard::Item;
use crate::v3::domain::kinds::metric::CompileAgainst;
use crate::v3::domain::kinds::metric::answerable::EffectiveClock;
use crate::v3::domain::kinds::widget::WidgetError;
use crate::v3::domain::kinds::{self, KindError};
use crate::v3::domain::personal::SettingsError;
use crate::v3::domain::query::composite::{Composite, CompositeError};
use crate::v3::domain::query::metric::Metric;
use crate::v3::domain::query::metric_query::{
    MetricQuery, MetricQueryError, MetricRunError, QueryScope,
};
use crate::v3::domain::query::time_window::WindowError;
use crate::v3::domain::violation::Violation;

mod drawn;
mod duplicate;
mod proposal;
#[cfg(test)]
mod tests;

pub(crate) use proposal::{Arrival, ProposalError, StoredItem};

#[derive(Debug, Error)]
pub(crate) enum CustomError {
    #[error("{} `{id}` was not found", kind.singular())]
    NotFound { kind: DefinitionKind, id: String },
    #[error("{DASHBOARD_NOT_EDITOR}")]
    NotEditor,
    #[error("{DASHBOARD_NOT_OWNER}")]
    NotOwner,
    #[error("{}", in_use(.used_by, *.hidden))]
    InUse { used_by: Vec<String>, hidden: u64 },
    #[error("widget `{widget}` draws this metric, and this change breaks it: {rule}")]
    BreaksWidget { widget: String, rule: WidgetError },
    #[error(transparent)]
    Widget(WidgetError),
    #[error("definition body is not valid: {0}")]
    Body(serde_json::Error),
    #[error(transparent)]
    Compile(MetricQueryError),
    #[error(transparent)]
    Composite(CompositeError),
    #[error(transparent)]
    Run(MetricRunError),
    #[error(transparent)]
    Store(DefinitionStoreError),
    #[error("dashboard time range: {0}")]
    Range(WindowError),
    #[error("no dataset named `{0}` is ready to be read")]
    DatasetNotReady(String),
    #[error(transparent)]
    Datasets(crate::v3::domain::datasets::DatasetStoreError),
    #[error("this dataset cannot answer that metric - {}", crate::v3::domain::violation::said(.0))]
    Unanswerable(Vec<Violation>),
    #[error(transparent)]
    Personal(SettingsError),
}

impl From<KindError> for CustomError {
    fn from(error: KindError) -> Self {
        match error {
            KindError::Widget(source) => Self::Widget(source),
            KindError::Body(source) => Self::Body(source),
            KindError::Compile(source) => Self::Compile(source),
            KindError::Composite(source) => Self::Composite(source),
            KindError::Range(source) => Self::Range(source),
            KindError::Store(source) => Self::Store(source),
            KindError::DatasetNotReady(named) => Self::DatasetNotReady(named),
            KindError::Datasets(source) => Self::Datasets(source),
            KindError::Unanswerable(violations) => Self::Unanswerable(violations),
        }
    }
}

impl CustomError {
    pub(crate) fn is_about_the_caller(&self) -> bool {
        match self {
            Self::NotFound { .. }
            | Self::NotEditor
            | Self::NotOwner
            | Self::InUse { .. }
            | Self::BreaksWidget { .. }
            | Self::Widget(_)
            | Self::Body(_)
            | Self::Range(_)
            | Self::DatasetNotReady(_)
            | Self::Unanswerable(_)
            | Self::Personal(_)
            | Self::Compile(_)
            | Self::Composite(_) => true,
            Self::Run(_) | Self::Store(_) | Self::Datasets(_) => false,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Surfaces<'a> {
    definitions: &'a dyn DefinitionStore,
    datasets: &'a dyn Datasets,
    over: CompileAgainst<'a>,
    caller: Caller,
}

impl<'a> Surfaces<'a> {
    pub(crate) fn new(
        definitions: &'a dyn DefinitionStore,
        datasets: &'a dyn Datasets,
        datasets_database: &'a str,
        people: &'a QueryScope,
        caller: Caller,
    ) -> Self {
        Self {
            definitions,
            datasets,
            over: CompileAgainst {
                database: datasets_database,
                people,
            },
            caller,
        }
    }

    pub(crate) fn caller(&self) -> Caller {
        self.caller
    }

    pub(crate) async fn page(
        &self,
        kind: LibraryKind,
        needle: &str,
        page: Page,
    ) -> Result<ListedPage, CustomError> {
        self.definitions
            .page(kind, needle.trim(), page)
            .await
            .map_err(CustomError::Store)
    }

    pub(crate) async fn page_entries(
        &self,
        kind: LibraryKind,
        needle: &str,
        page: Page,
    ) -> Result<LibraryPage, CustomError> {
        self.definitions
            .page_entries(kind, needle.trim(), page)
            .await
            .map_err(CustomError::Store)
    }

    pub(crate) async fn drawn_metric_names(
        &self,
        widgets: &[LibraryEntry],
    ) -> Result<HashMap<String, String>, CustomError> {
        let mut drawn: Vec<&str> = widgets
            .iter()
            .filter_map(|widget| kinds::widget::drawn_metric(&widget.body))
            .collect();
        drawn.sort_unstable();
        drawn.dedup();

        self.definitions
            .names_of(LibraryKind::Metric, &drawn)
            .await
            .map_err(CustomError::Store)
    }

    pub(crate) async fn page_dashboards(
        &self,
        query: &DashboardQuery,
        page: Page,
    ) -> Result<DashboardPage, CustomError> {
        self.definitions
            .page_dashboards(self.caller, query, page)
            .await
            .map_err(CustomError::Store)
    }

    pub(crate) async fn list(&self, kind: DefinitionKind) -> Result<Vec<String>, CustomError> {
        self.definitions
            .list(kind)
            .await
            .map_err(CustomError::Store)
    }

    pub(crate) async fn visibility(&self, id: &DefinitionId) -> Result<Visibility, CustomError> {
        self.definitions
            .visibility(id)
            .await
            .map_err(CustomError::Store)?
            .ok_or_else(|| not_found(DefinitionKind::Dashboard, id))
    }

    pub(crate) async fn seen(&self, id: &DefinitionId) -> Result<Seen, CustomError> {
        sight(self.definitions, id, self.caller)
            .await
            .map_err(CustomError::Store)?
            .ok_or_else(|| not_found(DefinitionKind::Dashboard, id))
    }

    pub(crate) async fn changeable(&self, id: &DefinitionId) -> Result<Seen, CustomError> {
        let seen = self.seen(id).await?;
        seen.access.change().map_err(refusal)?;

        Ok(seen)
    }

    async fn deletable(&self, id: &DefinitionId) -> Result<(), CustomError> {
        self.seen(id).await?.access.delete().map_err(refusal)
    }

    async fn sighted(&self, kind: DefinitionKind, id: &DefinitionId) -> Result<(), CustomError> {
        match kind {
            DefinitionKind::Metric | DefinitionKind::Widget => Ok(()),
            DefinitionKind::Dashboard => self.seen(id).await.map(|_| ()),
        }
    }

    async fn writable(&self, kind: DefinitionKind, id: &DefinitionId) -> Result<(), CustomError> {
        match kind {
            DefinitionKind::Metric | DefinitionKind::Widget => Ok(()),
            DefinitionKind::Dashboard => self.changeable(id).await.map(|_| ()),
        }
    }

    pub(crate) async fn get(
        &self,
        kind: DefinitionKind,
        id: &DefinitionId,
    ) -> Result<Value, CustomError> {
        self.sighted(kind, id).await?;

        self.definitions
            .get(kind, id)
            .await
            .map_err(CustomError::Store)?
            .ok_or_else(|| not_found(kind, id))
    }

    pub(crate) async fn read(
        &self,
        kind: DefinitionKind,
        id: &DefinitionId,
    ) -> Result<StoredDefinition, CustomError> {
        self.sighted(kind, id).await?;

        self.definitions
            .read(kind, id)
            .await
            .map_err(CustomError::Store)?
            .ok_or_else(|| not_found(kind, id))
    }

    pub(crate) async fn arrange(
        &self,
        id: &DefinitionId,
        items: &[Item],
    ) -> Result<Value, CustomError> {
        self.changeable(id).await?;
        let previous = self.read(DefinitionKind::Dashboard, id).await?;

        for drawn in items.iter().filter_map(Item::widget) {
            let missing = || CustomError::NotFound {
                kind: DefinitionKind::Widget,
                id: drawn.to_owned(),
            };
            let widget = DefinitionId::parse(drawn).map_err(|_| missing())?;
            if self
                .definitions
                .get(DefinitionKind::Widget, &widget)
                .await
                .map_err(CustomError::Store)?
                .is_none()
            {
                return Err(missing());
            }
        }

        let body = kinds::dashboard::laid_out(previous.body, items).map_err(CustomError::Body)?;
        let label =
            DefinitionLabel::parse(&previous.name).unwrap_or_else(|_| DefinitionLabel::of_id(id));
        self.store_replacing(DefinitionKind::Dashboard, id, &label, &body)
            .await?;

        Ok(body)
    }

    pub(crate) async fn create(
        &self,
        kind: DefinitionKind,
        name: &DefinitionLabel,
        body: &Value,
    ) -> Result<DefinitionId, CustomError> {
        let body = &kinds::stored(kind, body);
        kinds::check(kind, body, self.definitions, self.datasets, self.over).await?;

        let id = DefinitionId::generate();
        let changes = creating(kind, &id, name, body.clone(), self.caller.person);
        self.definitions
            .apply(&changes)
            .await
            .map_err(CustomError::Store)?;

        Ok(id)
    }

    pub(crate) async fn replace(
        &self,
        kind: DefinitionKind,
        id: &DefinitionId,
        name: &DefinitionLabel,
        body: &Value,
    ) -> Result<(), CustomError> {
        self.writable(kind, id).await?;
        let body = &kinds::stored(kind, body);
        kinds::check(kind, body, self.definitions, self.datasets, self.over).await?;
        self.keeps_its_personal_settings(kind, id, body).await?;
        let replaced = [Definition::new(kind, id.clone(), body.clone())];
        self.keeps_its_widgets(&replaced).await?;

        self.store_replacing(kind, id, name, body).await
    }

    pub(super) async fn keeps_its_widgets(&self, batch: &[Definition]) -> Result<(), CustomError> {
        let arriving = Arriving::new(self.definitions, batch);
        let metrics = batch
            .iter()
            .filter(|arriving| arriving.kind == DefinitionKind::Metric);

        for metric in metrics {
            let drawing = self
                .holders_among(DefinitionKind::Widget, DefinitionKind::Metric, &metric.id)
                .await?;
            for widget in drawing {
                self.still_drawn(&arriving, widget).await?;
            }
        }

        Ok(())
    }

    async fn still_drawn(
        &self,
        arriving: &Arriving<'_>,
        widget: Holder,
    ) -> Result<(), CustomError> {
        let Ok(id) = DefinitionId::parse(&widget.id) else {
            return Ok(());
        };
        let Some(body) = arriving
            .get(DefinitionKind::Widget, &id)
            .await
            .map_err(CustomError::Store)?
        else {
            return Ok(());
        };

        let after = kinds::check(
            DefinitionKind::Widget,
            &body,
            arriving,
            self.datasets,
            self.over,
        )
        .await;
        let rule = match after {
            Ok(()) => return Ok(()),
            Err(KindError::Widget(rule)) => rule,
            Err(other) => return Err(other.into()),
        };

        let before = kinds::check(
            DefinitionKind::Widget,
            &body,
            self.definitions,
            self.datasets,
            self.over,
        )
        .await;
        match before {
            Ok(()) => Err(CustomError::BreaksWidget {
                widget: widget.name,
                rule,
            }),
            Err(KindError::Widget(_)) => Ok(()),
            Err(other) => Err(other.into()),
        }
    }

    async fn keeps_its_personal_settings(
        &self,
        kind: DefinitionKind,
        id: &DefinitionId,
        body: &Value,
    ) -> Result<(), CustomError> {
        if kind != DefinitionKind::Metric {
            return Ok(());
        }
        let Some(settings) = self
            .definitions
            .personal_of(id)
            .await
            .map_err(CustomError::Store)?
        else {
            return Ok(());
        };

        let metric: MetricQuery =
            serde_json::from_value(body.clone()).map_err(CustomError::Body)?;
        let declaration = match metric.dataset() {
            Some(named) => datasets::ready(self.datasets, named)
                .await
                .map_err(CustomError::Datasets)?
                .map(|ready| ready.declaration),
            None => None,
        };
        settings
            .check_timed(&metric, declaration.as_ref())
            .map_err(CustomError::Personal)?;

        Ok(())
    }

    async fn store_replacing(
        &self,
        kind: DefinitionKind,
        id: &DefinitionId,
        name: &DefinitionLabel,
        body: &Value,
    ) -> Result<(), CustomError> {
        let replaced = self
            .definitions
            .replace(kind, id, name, body)
            .await
            .map_err(CustomError::Store)?;

        if replaced {
            return Ok(());
        }

        Err(not_found(kind, id))
    }

    pub(crate) async fn clock_of(
        &self,
        kind: DefinitionKind,
        body: &Value,
    ) -> Option<EffectiveClock> {
        match kind {
            DefinitionKind::Metric => {}
            DefinitionKind::Widget | DefinitionKind::Dashboard => return None,
        }

        let metric = match Metric::parse(body.clone()).ok()? {
            Metric::Query(query) => query,
            Metric::Composite(composite) => return self.composite_clock(&composite).await,
        };
        let Some(named) = metric.dataset() else {
            return EffectiveClock::of_table(&metric);
        };
        let held = datasets::ready(self.datasets, named).await;
        let ready = match held {
            Ok(ready) => ready?,
            Err(error) => {
                tracing::error!(error = ?error, "could not read a metric's dataset");
                return None;
            }
        };

        EffectiveClock::of(&metric, &ready.declaration)
    }

    async fn composite_clock(&self, composite: &Composite) -> Option<EffectiveClock> {
        let read =
            kinds::metric::composite::children(composite, self.definitions, self.datasets).await;
        let error = match read {
            Ok(children) => return children.clock(),
            Err(error) => CustomError::from(error),
        };

        if !error.is_about_the_caller() {
            tracing::error!(error = ?error, "could not read the metrics a composite combines");
        }
        None
    }

    pub(crate) async fn delete(
        &self,
        kind: DefinitionKind,
        id: &DefinitionId,
    ) -> Result<(), CustomError> {
        match kind {
            DefinitionKind::Metric | DefinitionKind::Widget => {}
            DefinitionKind::Dashboard => self.deletable(id).await?,
        }
        let dependents = self.dependents_of(kind, id).await?;
        if !dependents.is_empty() {
            return Err(CustomError::InUse {
                used_by: dependents
                    .holders
                    .into_iter()
                    .map(|holder| holder.name)
                    .collect(),
                hidden: dependents.hidden,
            });
        }

        let removed = self
            .definitions
            .delete(kind, id)
            .await
            .map_err(CustomError::Store)?;

        if removed {
            return Ok(());
        }

        Err(not_found(kind, id))
    }

    pub(crate) async fn check_batch(&self, batch: &[Definition]) -> Result<(), CustomError> {
        let arriving = Arriving::new(self.definitions, batch);

        for arriving_definition in batch {
            kinds::check(
                arriving_definition.kind,
                &arriving_definition.body,
                &arriving,
                self.datasets,
                self.over,
            )
            .await?;
        }

        Ok(())
    }

    pub(crate) async fn dependents_of(
        &self,
        kind: DefinitionKind,
        id: &DefinitionId,
    ) -> Result<Dependents, CustomError> {
        let mut dependents = Dependents::default();

        for holder in kinds::referred_to_by(kind) {
            for found in self.holders_among(*holder, kind, id).await? {
                if self.shows(&found).await? {
                    dependents.holders.push(found);
                } else {
                    dependents.hidden += 1;
                }
            }
        }

        Ok(dependents)
    }

    async fn shows(&self, holder: &Holder) -> Result<bool, CustomError> {
        match holder.kind {
            DefinitionKind::Metric | DefinitionKind::Widget => Ok(true),
            DefinitionKind::Dashboard => {
                let Ok(id) = DefinitionId::parse(&holder.id) else {
                    return Ok(false);
                };
                let seen = sight(self.definitions, &id, self.caller)
                    .await
                    .map_err(CustomError::Store)?;

                Ok(seen.is_some())
            }
        }
    }

    async fn holders_among(
        &self,
        holder: DefinitionKind,
        kind: DefinitionKind,
        id: &DefinitionId,
    ) -> Result<Vec<Holder>, CustomError> {
        let mut found = Vec::new();

        for holder_id in self.list(holder).await? {
            let Ok(parsed) = DefinitionId::parse(&holder_id) else {
                continue;
            };
            let Some(stored) = self
                .definitions
                .read(holder, &parsed)
                .await
                .map_err(CustomError::Store)?
            else {
                continue;
            };

            if names(holder, &stored.body, kind, id) {
                found.push(Holder {
                    kind: holder,
                    id: holder_id,
                    name: stored.name,
                });
            }
        }

        Ok(found)
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Dependents {
    pub(crate) holders: Vec<Holder>,
    pub(crate) hidden: u64,
}

impl Dependents {
    pub(crate) fn is_empty(&self) -> bool {
        self.holders.is_empty() && self.hidden == 0
    }
}

pub(crate) fn creating(
    kind: DefinitionKind,
    id: &DefinitionId,
    name: &DefinitionLabel,
    body: Value,
    owner: PersonId,
) -> Vec<Change> {
    let create = Change::Create(kind, id.clone(), name.clone(), body);

    match kind {
        DefinitionKind::Metric | DefinitionKind::Widget => vec![create],
        DefinitionKind::Dashboard => vec![
            create,
            Change::Own {
                dashboard: id.clone(),
                owner,
            },
        ],
    }
}

fn in_use(used_by: &[String], hidden: u64) -> String {
    let unseen = match hidden {
        0 => None,
        1 => Some("1 dashboard you cannot see".to_owned()),
        many => Some(format!("{many} dashboards you cannot see")),
    };

    match (used_by.is_empty(), unseen) {
        (_, None) => format!("still in use by {}", used_by.join(", ")),
        (true, Some(unseen)) => format!("still in use by {unseen}"),
        (false, Some(unseen)) => format!("still in use by {} and {unseen}", used_by.join(", ")),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Holder {
    pub(crate) kind: DefinitionKind,
    pub(crate) id: String,
    pub(crate) name: String,
}

fn refusal(refused: Refused) -> CustomError {
    match refused {
        Refused::NotEditor | Refused::Ownerless | Refused::EditorByFolder => CustomError::NotEditor,
        Refused::NotOwner => CustomError::NotOwner,
    }
}

fn not_found(kind: DefinitionKind, id: &DefinitionId) -> CustomError {
    CustomError::NotFound {
        kind,
        id: id.as_str().to_owned(),
    }
}

fn names(holder: DefinitionKind, body: &Value, kind: DefinitionKind, id: &DefinitionId) -> bool {
    kinds::refers_to(holder, body)
        .into_iter()
        .any(|reference| reference.kind == kind && reference.id == id.as_str())
}
