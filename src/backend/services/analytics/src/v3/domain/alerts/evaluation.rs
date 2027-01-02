use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::condition::{Condition, evaluate};
use super::rule::{AlertRule, AlertStore, AlertStoreError, Recorded, Recording};
use super::scalar::{Outcome, UnknownReason};
use crate::v3::domain::access::TenantId;
use crate::v3::domain::definition::DefinitionId;
use crate::v3::domain::metric_run::MetricRuns;
use crate::v3::domain::query::metric_query::MetricRunError;
use crate::v3::domain::query::time_window::WindowRequest;
use crate::v3::domain::surfaces::CustomError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct EvaluationJob {
    pub(crate) tenant: TenantId,
    pub(crate) rule_id: Uuid,
    pub(crate) revision: u32,
}

#[derive(Debug)]
pub(crate) enum Evaluated {
    Recorded(Recorded),
    Skipped(Skipped),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Skipped {
    RuleMissing,
    RuleDisabled,
    RevisionReplaced,
}

impl Skipped {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::RuleMissing => "rule_missing",
            Self::RuleDisabled => "rule_disabled",
            Self::RevisionReplaced => "revision_replaced",
        }
    }
}

#[derive(Debug)]
pub(crate) struct Evaluator<'a> {
    store: &'a dyn AlertStore,
    runs: MetricRuns<'a>,
}

impl<'a> Evaluator<'a> {
    pub(crate) fn new(store: &'a dyn AlertStore, runs: MetricRuns<'a>) -> Self {
        Self { store, runs }
    }

    pub(crate) async fn evaluate(&self, job: EvaluationJob) -> Result<Evaluated, AlertStoreError> {
        let Some(rule) = self.store.get(job.rule_id).await? else {
            return Ok(Evaluated::Skipped(Skipped::RuleMissing));
        };
        if !rule.enabled {
            return Ok(Evaluated::Skipped(Skipped::RuleDisabled));
        }
        if rule.revision != job.revision {
            return Ok(Evaluated::Skipped(Skipped::RevisionReplaced));
        }

        let evaluated_at = Utc::now();
        let observed = self.observe(&rule, evaluated_at).await;
        let recorded = self
            .store
            .record(Recording {
                rule_id: rule.id,
                revision: rule.revision,
                outcome: observed.outcome,
                metric_name: observed.metric_name,
                evaluated_at,
            })
            .await?;

        Ok(Evaluated::Recorded(recorded))
    }

    async fn observe(&self, rule: &AlertRule, evaluated_at: DateTime<Utc>) -> Observed {
        let label = rule.spec.name.as_str();
        let window = match rule.spec.window() {
            Ok(window) => window,
            Err(error) => {
                tracing::warn!(rule = %label, %error, "an alert's range no longer parses");
                return Observed {
                    outcome: Outcome::Unknown(UnknownReason::CompileFailed),
                    metric_name: None,
                };
            }
        };

        observe(
            &self.runs,
            label,
            &rule.spec.metric,
            &window,
            &rule.spec.condition,
            &rule.spec.context_columns,
            evaluated_at,
        )
        .await
    }
}

#[derive(Debug)]
pub(crate) struct Observed {
    pub(crate) outcome: Outcome,
    pub(crate) metric_name: Option<String>,
}

pub(crate) async fn observe(
    runs: &MetricRuns<'_>,
    label: &str,
    metric: &DefinitionId,
    window: &WindowRequest,
    condition: &Condition,
    context: &[String],
    evaluated_at: DateTime<Utc>,
) -> Observed {
    match runs.run_named(metric, window).await {
        Ok(run) => Observed {
            outcome: evaluate(
                &run.result,
                condition,
                &run.columns.groups,
                context,
                run.columns.imposed_limit,
                evaluated_at,
            ),
            metric_name: Some(run.name),
        },
        Err(error) => Observed {
            outcome: Outcome::Unknown(unknown_because(label, &error)),
            metric_name: None,
        },
    }
}

fn unknown_because(rule: &str, error: &CustomError) -> UnknownReason {
    match error {
        CustomError::NotFound { .. } => UnknownReason::MetricMissing,
        CustomError::Run(MetricRunError::Timeout) => UnknownReason::Timeout,
        CustomError::Run(source) => {
            tracing::error!(rule = %rule, error = ?source, "an alert's metric did not run");
            UnknownReason::RunFailed
        }
        CustomError::Store(source) => {
            tracing::error!(rule = %rule, error = ?source, "an alert's metric could not be read");
            UnknownReason::RunFailed
        }
        CustomError::Datasets(source) => {
            tracing::error!(rule = %rule, error = ?source, "an alert's dataset could not be read");
            UnknownReason::RunFailed
        }
        CustomError::Body(_)
        | CustomError::Compile(_)
        | CustomError::Composite(_)
        | CustomError::Range(_)
        | CustomError::DatasetNotReady(_)
        | CustomError::Unanswerable(_)
        | CustomError::InUse { .. }
        | CustomError::BreaksWidget { .. }
        | CustomError::NotEditor
        | CustomError::NotOwner
        | CustomError::Widget(_)
        | CustomError::Personal(_) => {
            tracing::warn!(rule = %rule, %error, "an alert's metric does not compile");
            UnknownReason::CompileFailed
        }
    }
}
