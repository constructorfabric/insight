use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use async_trait::async_trait;
use thiserror::Error;
use uuid::Uuid;

use super::evaluation::EvaluationJob;
use super::rule::AlertRule;
use crate::v3::domain::access::TenantId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Scheduled {
    pub(crate) job: EvaluationJob,
    pub(crate) every_secs: u32,
}

impl Scheduled {
    pub(crate) fn of(tenant: TenantId, rule: &AlertRule) -> Self {
        Self {
            job: EvaluationJob {
                tenant,
                rule_id: rule.id,
                revision: rule.revision,
            },
            every_secs: rule.spec.interval_secs,
        }
    }

    pub(crate) fn key(&self) -> RuleKey {
        RuleKey::of(self.job.tenant, self.job.rule_id)
    }
}

// INVARIANT: rule ids repeat across tenants, so the key holds the tenant. A
// key without a tenant is from an older release; reconciling removes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct RuleKey {
    pub(crate) tenant: Option<TenantId>,
    pub(crate) rule_id: Uuid,
}

impl RuleKey {
    pub(crate) const fn of(tenant: TenantId, rule_id: Uuid) -> Self {
        Self {
            tenant: Some(tenant),
            rule_id,
        }
    }
}

#[async_trait]
pub(crate) trait AlertSchedule: Send + Sync + fmt::Debug {
    async fn upsert(&self, scheduled: Scheduled) -> Result<(), ScheduleError>;

    async fn remove(&self, key: RuleKey) -> Result<(), ScheduleError>;

    async fn scheduled(&self) -> Result<Vec<RuleKey>, ScheduleError>;
}

#[derive(Debug, Error)]
#[error("the alert schedule could not be reached")]
pub(crate) struct ScheduleError(#[source] pub(crate) Box<dyn std::error::Error + Send + Sync>);

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Reconciled {
    pub(crate) scheduled: usize,
    pub(crate) removed: usize,
}

#[derive(Debug, Default)]
pub(crate) struct Enabled {
    pub(crate) rules: BTreeMap<TenantId, Vec<AlertRule>>,
    pub(crate) unread: BTreeSet<TenantId>,
}

impl Enabled {
    fn holds(&self, key: RuleKey) -> bool {
        let Some(tenant) = key.tenant else {
            return false;
        };
        self.unread.contains(&tenant)
            || self
                .rules
                .get(&tenant)
                .is_some_and(|rules| rules.iter().any(|rule| rule.id == key.rule_id))
    }
}

pub(crate) async fn reconcile(
    schedule: &dyn AlertSchedule,
    enabled: &Enabled,
) -> Result<Reconciled, ScheduleError> {
    let mut reconciled = Reconciled::default();

    for (tenant, rules) in &enabled.rules {
        for rule in rules {
            schedule.upsert(Scheduled::of(*tenant, rule)).await?;
            reconciled.scheduled += 1;
        }
    }

    for held in schedule.scheduled().await? {
        if enabled.holds(held) {
            continue;
        }
        schedule.remove(held).await?;
        reconciled.removed += 1;
    }

    Ok(reconciled)
}
