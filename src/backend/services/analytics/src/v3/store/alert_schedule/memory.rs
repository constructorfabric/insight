use std::collections::BTreeMap;
use std::sync::Mutex;

use async_trait::async_trait;
use uuid::Uuid;

use crate::v3::domain::access::TenantId;
use crate::v3::domain::alerts::schedule::{AlertSchedule, RuleKey, ScheduleError, Scheduled};

#[derive(Debug, Default)]
pub(crate) struct MemorySchedule {
    held: Mutex<BTreeMap<RuleKey, Scheduled>>,
    failing: bool,
}

impl MemorySchedule {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn refusing() -> Self {
        Self {
            failing: true,
            ..Self::default()
        }
    }

    fn check(&self) -> Result<(), ScheduleError> {
        if self.failing {
            return Err(ScheduleError(Box::new(std::io::Error::other(
                "schedule is down",
            ))));
        }

        Ok(())
    }

    pub(crate) fn hold_untenanted(&self, rule_id: Uuid) {
        self.lock().insert(
            RuleKey {
                tenant: None,
                rule_id,
            },
            Scheduled {
                job: crate::v3::domain::alerts::evaluation::EvaluationJob {
                    tenant: TenantId::TEST,
                    rule_id,
                    revision: 1,
                },
                every_secs: 60,
            },
        );
    }

    pub(crate) fn keys(&self) -> Vec<RuleKey> {
        self.lock().keys().copied().collect()
    }

    pub(crate) fn entries(&self) -> Vec<Scheduled> {
        self.lock().values().copied().collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<RuleKey, Scheduled>> {
        self.held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[async_trait]
impl AlertSchedule for MemorySchedule {
    async fn upsert(&self, scheduled: Scheduled) -> Result<(), ScheduleError> {
        self.check()?;
        self.lock().insert(scheduled.key(), scheduled);

        Ok(())
    }

    async fn remove(&self, key: RuleKey) -> Result<(), ScheduleError> {
        self.check()?;
        self.lock().remove(&key);

        Ok(())
    }

    async fn scheduled(&self) -> Result<Vec<RuleKey>, ScheduleError> {
        Ok(self.lock().keys().copied().collect())
    }
}

#[derive(Debug, Default)]
pub(crate) struct MemoryDeliveries {
    queued: Mutex<Vec<(TenantId, Uuid)>>,
}

impl MemoryDeliveries {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn queued(&self) -> Vec<Uuid> {
        self.queued_by_tenant()
            .into_iter()
            .map(|(_, id)| id)
            .collect()
    }

    pub(crate) fn queued_by_tenant(&self) -> Vec<(TenantId, Uuid)> {
        self.queued
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl crate::v3::domain::alerts::delivery::Deliveries for MemoryDeliveries {
    async fn enqueue(&self, tenant: TenantId, notification_id: Uuid) -> Result<(), ScheduleError> {
        let mut queued = self
            .queued
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !queued.contains(&(tenant, notification_id)) {
            queued.push((tenant, notification_id));
        }

        Ok(())
    }
}
