use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use uuid::Uuid;

use super::dto::{ScheduleResponse, SuspensionState};
use super::{Error, Instance, Tenant, apply};
use crate::infra::cluster::Cluster;

#[derive(Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Each pause has its own source and is reported on its own."
)]
pub(super) struct Suspension {
    manual: bool,
    revision: Option<String>,
    legacy: bool,
    technical: bool,
    /// `tenants[].suspended` in the chart (#4390).
    tenant: bool,
    settings_unapplied: bool,
}

impl Suspension {
    pub(super) fn etag(&self) -> String {
        format!("\"suspend-{}\"", self.choice())
    }

    pub(super) fn choice(&self) -> &str {
        self.revision.as_deref().unwrap_or("0")
    }

    pub(super) fn pending(&self, observed: &apply::Observation) -> bool {
        observed
            .live
            .as_ref()
            .is_some_and(|live| live.suspended != self.expected())
            || (self.revision.is_some()
                && observed.suspension_choice.as_deref() != Some(self.choice()))
    }

    pub(super) fn expected(&self) -> bool {
        self.manual || self.legacy || self.technical || self.tenant || self.settings_unapplied
    }

    pub(super) fn take_legacy(&mut self, observed: &apply::Observation) {
        self.legacy |= observed.unmanaged_pause;
    }

    pub(super) fn attach(&self, response: &mut ScheduleResponse, pending: bool) {
        let etag = self.etag();
        if let Some(live) = &mut response.live {
            live.suspension_etag = Some(etag.clone());
        }
        response.suspension = Some(self.state(etag, pending));
    }

    fn state(&self, etag: String, pending: bool) -> SuspensionState {
        SuspensionState {
            manual: self.manual,
            technical: self.technical,
            tenant: self.tenant,
            legacy: self.legacy,
            etag,
            pending,
        }
    }
}

pub(super) async fn read(
    db: &DatabaseConnection,
    cluster: &Cluster,
    tenant: Tenant,
    instance: &Instance,
) -> Result<Suspension, Error> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::MySql,
            "SELECT
                 CAST(COALESCE(s.manual_paused, FALSE) AS UNSIGNED) AS manual,
                 s.manual_revision AS revision,
                 CAST(COALESCE(s.legacy_paused, FALSE) AS UNSIGNED) AS legacy,
                 CAST(COALESCE(p.phase = 'active' OR
                     (p.phase = 'catalog' AND NOT (s.catalog_generation <=> p.generation)), FALSE)
                     AS UNSIGNED) AS technical,
                 CAST(COALESCE(s.settings_unapplied, FALSE) AS UNSIGNED) AS settings_unapplied
             FROM (SELECT 1 AS id) AS scope
             LEFT JOIN connector_cutover_pause p ON p.id = scope.id
             LEFT JOIN connector_suspensions s
                 ON s.insight_tenant_id = ? AND s.connector = ? AND s.source_id = ?",
            [
                tenant.id().into(),
                instance.connector.as_str().into(),
                instance.source_id.as_str().into(),
            ],
        ))
        .await?
        .ok_or_else(|| sea_orm::DbErr::RecordNotFound("connector suspension".to_owned()))?;
    Ok(Suspension {
        manual: row.try_get::<u64>("", "manual")? != 0,
        revision: row.try_get("", "revision")?,
        legacy: row.try_get::<u64>("", "legacy")? != 0,
        technical: row.try_get::<u64>("", "technical")? != 0,
        tenant: cluster.suspended_tenants.contains(&tenant.id()),
        settings_unapplied: row.try_get::<u64>("", "settings_unapplied")? != 0,
    })
}

pub(super) async fn save(
    db: &DatabaseConnection,
    tenant: Tenant,
    instance: &Instance,
    state: &mut Suspension,
    manual: bool,
) -> Result<(), Error> {
    if state.manual != manual {
        state.revision = Some(Uuid::now_v7().to_string());
    }
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::MySql,
        "INSERT INTO connector_suspensions
             (insight_tenant_id, connector, source_id, manual_paused, manual_revision, legacy_paused)
         VALUES (?, ?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE manual_paused = VALUES(manual_paused),
             manual_revision = VALUES(manual_revision), legacy_paused = VALUES(legacy_paused)",
        [
            tenant.id().into(),
            instance.connector.as_str().into(),
            instance.source_id.as_str().into(),
            manual.into(),
            state.revision.clone().into(),
            state.legacy.into(),
        ],
    ))
    .await?;
    state.manual = manual;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_suspended_tenant_pauses_the_schedule_and_is_reported_apart_from_a_cutover() {
        for (tenant, technical) in [(true, false), (false, true), (false, false)] {
            let suspension = Suspension {
                technical,
                tenant,
                ..Suspension::default()
            };
            let state = suspension.state(suspension.etag(), false);

            assert_eq!(suspension.expected(), tenant || technical);
            assert_eq!((state.tenant, state.technical), (tenant, technical));
        }
    }

    #[test]
    fn unapplied_settings_pause_the_schedule_and_are_not_reported_as_a_manual_pause() {
        let suspension = Suspension {
            settings_unapplied: true,
            ..Suspension::default()
        };
        let state = suspension.state(suspension.etag(), false);

        assert!(suspension.expected());
        assert!(!state.manual);
    }
}
