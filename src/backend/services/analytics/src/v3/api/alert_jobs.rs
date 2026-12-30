use std::sync::Arc;

use async_trait::async_trait;

use super::AppState;
use crate::v3::domain::access::TenantId;
use crate::v3::domain::alerts::delivery::{Delivered, Deliveries, DeliveryJob};
use crate::v3::domain::alerts::evaluation::{Evaluated, EvaluationJob};
use crate::v3::domain::alerts::rule::AlertStoreError;
use crate::v3::domain::alerts::schedule::{Enabled, reconcile};

#[derive(Debug)]
pub(crate) struct AlertJobs(pub(crate) Arc<AppState>);

#[async_trait]
impl crate::v3::store::alert_schedule::Checks for AlertJobs {
    async fn evaluate(&self, job: EvaluationJob) -> Result<Evaluated, AlertStoreError> {
        let stores = self.0.stores(job.tenant);
        let evaluator = self
            .0
            .alert_evaluator_with(&stores)
            .unwrap_or_else(|| unreachable!("the worker is started only with alerts on"));

        evaluator.evaluate(job).await
    }

    fn deliveries(&self) -> &dyn Deliveries {
        self.0
            .alert_deliveries()
            .unwrap_or_else(|| unreachable!("the worker is started only with alerts on"))
    }
}

#[async_trait]
impl crate::v3::store::alert_schedule::Sends for AlertJobs {
    async fn deliver(
        &self,
        job: DeliveryJob,
        attempt: u32,
        max_attempts: u32,
    ) -> Result<Delivered, AlertStoreError> {
        let stores = self.0.stores(job.tenant);
        let deliverer = self
            .0
            .alert_deliverer_with(&stores)
            .unwrap_or_else(|| unreachable!("the worker is started only with alerts on"));

        deliverer.deliver(job, attempt, max_attempts).await
    }
}

pub(crate) async fn repair(app: &AppState) {
    let (Some(alerts), Some(schedule)) = (app.alerts.as_ref(), app.alert_schedule()) else {
        return;
    };
    let tenants = match alerts.tenants.tenants().await {
        Ok(tenants) => tenants,
        Err(error) => {
            tracing::error!(error = ?error, "The read of the tenants with alerts failed. The alert schedule stays as it is.");
            return;
        }
    };

    let mut enabled = Enabled::default();
    for tenant in tenants {
        requeue_owed(app, tenant).await;
        match alerts.store.of(tenant).enabled().await {
            Ok(rules) => {
                enabled.rules.insert(tenant, rules);
            }
            Err(error) => {
                tracing::error!(%tenant, error = ?error, "The read of the enabled alert rules failed. The checks of the tenant stay as they are.");
                enabled.unread.insert(tenant);
            }
        }
    }

    match reconcile(schedule, &enabled).await {
        Ok(reconciled) if reconciled.removed > 0 => {
            tracing::warn!(
                removed = reconciled.removed,
                "alert schedule held checks for rules that are gone"
            );
        }
        Ok(_) => {}
        Err(error) => tracing::error!(error = ?error, "the alert schedule could not be reconciled"),
    }
}

async fn requeue_owed(app: &AppState, tenant: TenantId) {
    let (Some(alerts), Some(deliveries)) = (app.alerts.as_ref(), app.alert_deliveries()) else {
        return;
    };
    let pending = match alerts.store.of(tenant).pending_notifications().await {
        Ok(pending) => pending,
        Err(error) => {
            tracing::error!(%tenant, error = ?error, "the owed notifications could not be read to reconcile");
            return;
        }
    };

    for notification in &pending {
        if let Err(error) = deliveries.enqueue(tenant, notification.id).await {
            tracing::error!(%tenant, notification_id = %notification.id, error = ?error, "an owed notification could not be queued again");
        }
    }
}

#[cfg(test)]
mod tests;
