use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::Utc;
use uuid::Uuid;

use super::attempt_columns;
use crate::v3::domain::access::TenantId;
use crate::v3::domain::alerts::condition::Condition;
use crate::v3::domain::alerts::delivery::Attempted;
use crate::v3::domain::alerts::rule::{
    Accepted, AlertPage, AlertRule, AlertStore, AlertStoreError, AlertSummary,
    DEFAULT_NOTIFICATIONS_KEPT_PER_RULE, EvaluationState, Notification, NotificationStatus,
    Recorded, Recording, RuleSpec, Write,
};
use crate::v3::domain::alerts::{Transition, last_valid_breached, transition};
use crate::v3::domain::definition::Page;

#[derive(Debug, Default)]
struct Stored {
    rules: BTreeMap<Uuid, AlertRule>,
    notifications: Vec<Notification>,
}

impl Stored {
    fn cancel_pending(&mut self, rule_id: Uuid) {
        for notification in &mut self.notifications {
            if notification.rule_id == rule_id && notification.status == NotificationStatus::Pending
            {
                notification.status = NotificationStatus::Cancelled;
            }
        }
    }

    fn trim(&mut self, rule_id: Uuid, kept_per_rule: u64) {
        let mut newest_first: Vec<(chrono::DateTime<Utc>, Uuid)> = self
            .notifications
            .iter()
            .filter(|notification| notification.rule_id == rule_id)
            .map(|notification| (notification.created_at, notification.id))
            .collect();
        newest_first.sort_by(|left, right| right.cmp(left));

        let kept: Vec<Uuid> = newest_first
            .into_iter()
            .take(usize::try_from(kept_per_rule).unwrap_or(usize::MAX))
            .map(|(_, id)| id)
            .collect();
        self.notifications.retain(|notification| {
            notification.rule_id != rule_id
                || notification.status == NotificationStatus::Pending
                || kept.contains(&notification.id)
        });
    }
}

#[derive(Debug)]
pub(crate) struct MemoryAlerts {
    stored: Arc<Mutex<BTreeMap<TenantId, Stored>>>,
    tenant: TenantId,
    notifications_kept_per_rule: u64,
    failing: bool,
}

impl Default for MemoryAlerts {
    fn default() -> Self {
        Self::keeping(DEFAULT_NOTIFICATIONS_KEPT_PER_RULE)
    }
}

impl crate::v3::store::Tenants<dyn AlertStore> for MemoryAlerts {
    fn of(&self, tenant: TenantId) -> Arc<dyn AlertStore> {
        Arc::new(self.scoped(tenant))
    }
}

struct TenantRows<'a> {
    all: std::sync::MutexGuard<'a, BTreeMap<TenantId, Stored>>,
    tenant: TenantId,
}

impl std::ops::Deref for TenantRows<'_> {
    type Target = Stored;

    fn deref(&self) -> &Stored {
        self.all
            .get(&self.tenant)
            .unwrap_or_else(|| panic!("lock() inserts the tenant's rows"))
    }
}

impl std::ops::DerefMut for TenantRows<'_> {
    fn deref_mut(&mut self) -> &mut Stored {
        self.all.entry(self.tenant).or_default()
    }
}

impl MemoryAlerts {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn keeping(notifications_kept_per_rule: u64) -> Self {
        Self {
            stored: Arc::default(),
            tenant: TenantId::TEST,
            notifications_kept_per_rule,
            failing: false,
        }
    }

    /// The same rows, seen as `tenant`.
    pub(crate) fn scoped(&self, tenant: TenantId) -> Self {
        Self {
            stored: Arc::clone(&self.stored),
            tenant,
            notifications_kept_per_rule: self.notifications_kept_per_rule,
            failing: self.failing,
        }
    }

    pub(crate) fn refusing() -> Self {
        Self {
            failing: true,
            ..Self::default()
        }
    }

    fn lock(&self) -> TenantRows<'_> {
        let mut all = self
            .stored
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        all.entry(self.tenant).or_default();

        TenantRows {
            all,
            tenant: self.tenant,
        }
    }

    fn check(&self) -> Result<(), AlertStoreError> {
        if self.failing {
            return Err(AlertStoreError::Database(sea_orm::DbErr::Custom(
                "store is down".to_owned(),
            )));
        }

        Ok(())
    }
}

fn as_a_row_holds_it(spec: RuleSpec) -> Result<RuleSpec, AlertStoreError> {
    let stored = spec.condition.to_stored();
    let condition =
        Condition::from_stored(&stored).ok_or(AlertStoreError::UnreadableRow(stored))?;

    Ok(RuleSpec { condition, ..spec })
}

#[async_trait]
impl crate::v3::domain::alerts::rule::AlertTenants for MemoryAlerts {
    async fn tenants(&self) -> Result<Vec<TenantId>, AlertStoreError> {
        self.check()?;
        let all = self
            .stored
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        Ok(all
            .iter()
            .filter(|(_, stored)| {
                stored.rules.values().any(|rule| rule.enabled)
                    || stored
                        .notifications
                        .iter()
                        .any(|notification| notification.status == NotificationStatus::Pending)
            })
            .map(|(tenant, _)| *tenant)
            .collect())
    }
}

#[async_trait]
impl AlertStore for MemoryAlerts {
    async fn create(&self, write: Write, max_rules: u64) -> Result<AlertRule, AlertStoreError> {
        self.check()?;
        let now = Utc::now();
        let rule = AlertRule {
            id: Uuid::now_v7(),
            spec: as_a_row_holds_it(write.spec)?,
            enabled: write.enabled,
            revision: 1,
            state: EvaluationState::default(),
            created_by: write.actor,
            created_at: now,
            updated_at: now,
        };

        let mut stored = self.lock();
        if stored.rules.len() as u64 >= max_rules {
            return Err(AlertStoreError::TooMany(max_rules));
        }
        stored.rules.insert(rule.id, rule.clone());

        Ok(rule)
    }

    async fn replace(
        &self,
        id: Uuid,
        expected_revision: u32,
        write: Write,
    ) -> Result<AlertRule, AlertStoreError> {
        self.check()?;
        let mut stored = self.lock();
        let current = stored
            .rules
            .get_mut(&id)
            .ok_or(AlertStoreError::NotFound(id))?;
        if current.revision != expected_revision {
            return Err(AlertStoreError::Conflict {
                id,
                current: current.revision,
                expected: expected_revision,
            });
        }

        current.spec = as_a_row_holds_it(write.spec)?;
        current.enabled = write.enabled;
        current.revision += 1;
        current.state = EvaluationState::default();
        current.updated_at = Utc::now();
        let rule = current.clone();
        if !rule.enabled {
            stored.cancel_pending(rule.id);
        }

        Ok(rule)
    }

    async fn get(&self, id: Uuid) -> Result<Option<AlertRule>, AlertStoreError> {
        self.check()?;

        Ok(self.lock().rules.get(&id).cloned())
    }

    async fn page(&self, needle: &str, page: Page) -> Result<AlertPage, AlertStoreError> {
        self.check()?;
        let needle = needle.to_lowercase();
        let mut matching: Vec<AlertSummary> = self
            .lock()
            .rules
            .values()
            .filter(|rule| {
                rule.spec.name.as_str().to_lowercase().contains(&needle)
                    || rule.spec.metric.as_str().to_lowercase().contains(&needle)
            })
            .map(|rule| AlertSummary {
                id: rule.id,
                name: rule.spec.name.clone(),
                metric: rule.spec.metric.clone(),
                enabled: rule.enabled,
            })
            .collect();
        matching.sort_by(|left, right| {
            left.name
                .as_str()
                .cmp(right.name.as_str())
                .then(left.id.cmp(&right.id))
        });
        let total = matching.len() as u64;
        let alerts = matching
            .into_iter()
            .skip(usize::try_from(page.offset()).unwrap_or(usize::MAX))
            .take(usize::try_from(page.limit()).unwrap_or(usize::MAX))
            .collect();

        Ok(AlertPage { alerts, total })
    }

    async fn enabled(&self) -> Result<Vec<AlertRule>, AlertStoreError> {
        self.check()?;

        Ok(self
            .lock()
            .rules
            .values()
            .filter(|rule| rule.enabled)
            .cloned()
            .collect())
    }

    async fn set_enabled(
        &self,
        id: Uuid,
        expected_revision: u32,
        enabled: bool,
    ) -> Result<AlertRule, AlertStoreError> {
        self.check()?;
        let mut stored = self.lock();
        let current = stored
            .rules
            .get_mut(&id)
            .ok_or(AlertStoreError::NotFound(id))?;
        if current.revision != expected_revision {
            return Err(AlertStoreError::Conflict {
                id,
                current: current.revision,
                expected: expected_revision,
            });
        }

        current.enabled = enabled;
        current.revision += 1;
        current.state = EvaluationState::default();
        current.updated_at = Utc::now();
        let rule = current.clone();
        if !enabled {
            stored.cancel_pending(rule.id);
        }

        Ok(rule)
    }

    async fn delete(&self, id: Uuid) -> Result<Option<AlertRule>, AlertStoreError> {
        self.check()?;
        let mut stored = self.lock();
        let removed = stored.rules.remove(&id);
        if let Some(rule) = &removed {
            stored
                .notifications
                .retain(|notification| notification.rule_id != rule.id);
        }

        Ok(removed)
    }

    async fn record(&self, recording: Recording) -> Result<Recorded, AlertStoreError> {
        self.check()?;
        let now = Utc::now();
        let mut stored = self.lock();
        let Some(current) = stored.rules.get_mut(&recording.rule_id) else {
            return Ok(Recorded::Stale);
        };
        if current.revision != recording.revision || !current.enabled {
            return Ok(Recorded::Stale);
        }

        let previous = current.state.last_valid_breached;
        let next = last_valid_breached(previous, &recording.outcome);
        current.state.breached_since = match (next, current.state.breached_since) {
            (Some(true), Some(since)) if previous == Some(true) => Some(since),
            (Some(true), _) => Some(recording.evaluated_at),
            (Some(false), _) => None,
            (None, since) => since,
        };
        current.state.last_valid_breached = next;
        current.state.last_evaluated_at = Some(recording.evaluated_at);

        let owed = transition(previous, &recording.outcome) == Transition::Notify;
        let notification = match (owed, recording.outcome.witness()) {
            (true, Some(witness)) => Some(Notification {
                id: Uuid::now_v7(),
                rule_id: current.id,
                rule_revision: current.revision,
                rule_name: current.spec.name.clone(),
                metric: current.spec.metric.clone(),
                metric_name: recording.metric_name.clone(),
                condition: current.spec.condition.clone(),
                context_columns: current.spec.context_columns.clone(),
                witness: witness.clone(),
                evaluated_at: recording.evaluated_at,
                destination: current.spec.destination.clone(),
                status: NotificationStatus::Pending,
                attempts: 0,
                last_error: None,
                provider_receipt: None,
                created_at: now,
            }),
            _ => None,
        };
        current.state.last_outcome = Some(recording.outcome);

        let rule = current.clone();
        if let Some(notification) = &notification {
            stored.notifications.push(notification.clone());
            stored.trim(rule.id, self.notifications_kept_per_rule);
        }

        Ok(Recorded::Accepted(Box::new(Accepted {
            rule,
            notification,
        })))
    }

    async fn notifications(
        &self,
        rule_id: Uuid,
        page: Page,
    ) -> Result<Vec<Notification>, AlertStoreError> {
        self.check()?;

        Ok(self
            .lock()
            .notifications
            .iter()
            .rev()
            .filter(|notification| notification.rule_id == rule_id)
            .skip(usize::try_from(page.offset()).unwrap_or(usize::MAX))
            .take(usize::try_from(page.limit()).unwrap_or(usize::MAX))
            .cloned()
            .collect())
    }

    async fn notification(&self, id: Uuid) -> Result<Option<Notification>, AlertStoreError> {
        self.check()?;

        Ok(self
            .lock()
            .notifications
            .iter()
            .find(|notification| notification.id == id)
            .cloned())
    }

    async fn pending_notifications(&self) -> Result<Vec<Notification>, AlertStoreError> {
        self.check()?;

        Ok(self
            .lock()
            .notifications
            .iter()
            .filter(|notification| notification.status == NotificationStatus::Pending)
            .cloned()
            .collect())
    }

    async fn record_attempt(
        &self,
        id: Uuid,
        attempted: &Attempted,
    ) -> Result<Option<Notification>, AlertStoreError> {
        self.check()?;
        let mut stored = self.lock();
        let Some(current) = stored.notifications.iter_mut().find(|notification| {
            notification.id == id && notification.status == NotificationStatus::Pending
        }) else {
            return Ok(None);
        };

        let columns = attempt_columns(attempted);
        current.attempts += 1;
        current.status = columns.status;
        current.last_error = columns.last_error;
        current.provider_receipt = columns.provider_receipt;

        Ok(Some(current.clone()))
    }
}
