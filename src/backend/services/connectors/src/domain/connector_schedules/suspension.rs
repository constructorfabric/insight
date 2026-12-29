use std::collections::HashMap;

use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, QueryResult, Statement};
use uuid::Uuid;

use super::dto::{ScheduleResponse, SuspensionState};
use super::{Error, Instance, Tenant, apply};
use crate::domain::connector_status::PauseCause;
use crate::infra::cluster::Cluster;

const TECHNICAL: &str = "CAST(COALESCE(p.phase = 'active' OR
    (p.phase = 'catalog' AND NOT (s.catalog_generation <=> p.generation)), FALSE) AS UNSIGNED)";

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
    /// `tenants[].suspended` in the chart.
    tenant: bool,
    settings_unapplied: bool,
    /// Another connector on the same Secret has unapplied settings.
    bundle_unapplied: bool,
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
        self.settings_unapplied || self.bundle_unapplied || !self.causes().is_empty()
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
            etag,
            pending,
        }
    }

    pub(crate) fn causes(&self) -> Vec<PauseCause> {
        let Self {
            manual,
            revision: _,
            legacy,
            technical,
            tenant,
            settings_unapplied: _,
            bundle_unapplied: _,
        } = self;
        [
            (*tenant || *legacy, PauseCause::Operator),
            (*technical, PauseCause::Upgrade),
            (*manual, PauseCause::Admin),
        ]
        .into_iter()
        .filter_map(|(holds, cause)| holds.then_some(cause))
        .collect()
    }
}

#[derive(Debug, Default)]
pub(crate) struct Pauses {
    by_instance: HashMap<(String, String), Suspension>,
    other: Suspension,
}

impl Pauses {
    pub(crate) fn of(&self, connector: &str, source_id: &str) -> Vec<PauseCause> {
        self.by_instance
            .get(&(connector.to_owned(), source_id.to_owned()))
            .unwrap_or(&self.other)
            .causes()
    }

    pub(crate) fn only_its_bundle_stops(&self, connector: &str, source_id: &str) -> bool {
        self.by_instance
            .get(&(connector.to_owned(), source_id.to_owned()))
            .is_some_and(|suspension| suspension.bundle_unapplied && suspension.causes().is_empty())
    }
}

pub(crate) async fn read_tenant(
    db: &DatabaseConnection,
    cluster: &Cluster,
    tenant: Tenant,
) -> Result<Pauses, Error> {
    read_pauses(db, cluster, tenant, "", Vec::new()).await
}

pub(crate) async fn read_instances(
    db: &DatabaseConnection,
    cluster: &Cluster,
    tenant: Tenant,
    instances: &[Instance],
) -> Result<Pauses, Error> {
    let scope = instances
        .iter()
        .map(|_| "(connector = ? AND source_id = ?)")
        .chain(std::iter::once("FALSE"))
        .collect::<Vec<_>>()
        .join(" OR ");
    let values = instances
        .iter()
        .flat_map(|instance| [instance.connector(), instance.source_id()])
        .map(Into::into)
        .collect();
    read_pauses(db, cluster, tenant, &format!(" AND ({scope})"), values).await
}

async fn read_pauses(
    db: &DatabaseConnection,
    cluster: &Cluster,
    tenant: Tenant,
    scope: &str,
    values: Vec<sea_orm::Value>,
) -> Result<Pauses, Error> {
    // INVARIANT: the row with no instance answers for every instance that has no suspension row.
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::MySql,
            format!(
                "SELECT s.connector, s.source_id,
                     CAST(COALESCE(s.manual_paused, FALSE) AS UNSIGNED) AS manual,
                     CAST(COALESCE(s.legacy_paused, FALSE) AS UNSIGNED) AS legacy,
                     CAST(COALESCE(s.bundle_unapplied, FALSE) AS UNSIGNED) AS bundle_unapplied,
                     {TECHNICAL} AS technical
                 FROM (SELECT 1 AS id) AS scope
                 LEFT JOIN connector_cutover_pause p ON p.id = scope.id
                 LEFT JOIN (
                     SELECT connector, source_id, manual_paused, legacy_paused, catalog_generation, bundle_unapplied
                     FROM connector_suspensions WHERE insight_tenant_id = ?{scope}
                     UNION ALL SELECT NULL, NULL, NULL, NULL, NULL, NULL
                 ) AS s ON TRUE"
            ),
            std::iter::once(tenant.id().into()).chain(values),
        ))
        .await?;
    let suspended_tenant = cluster.suspended_tenants.contains(&tenant.id());
    let mut pauses = Pauses {
        other: Suspension {
            tenant: suspended_tenant,
            ..Suspension::default()
        },
        ..Pauses::default()
    };
    for row in rows {
        let suspension = Suspension {
            revision: None,
            tenant: suspended_tenant,
            ..flags(&row)?
        };
        let connector: Option<String> = row.try_get("", "connector")?;
        let source_id: Option<String> = row.try_get("", "source_id")?;
        match connector.zip(source_id) {
            Some(key) => drop(pauses.by_instance.insert(key, suspension)),
            None => pauses.other = suspension,
        }
    }
    Ok(pauses)
}

fn flags(row: &QueryResult) -> Result<Suspension, sea_orm::DbErr> {
    Ok(Suspension {
        manual: row.try_get::<u64>("", "manual")? != 0,
        legacy: row.try_get::<u64>("", "legacy")? != 0,
        technical: row.try_get::<u64>("", "technical")? != 0,
        bundle_unapplied: row.try_get::<u64>("", "bundle_unapplied")? != 0,
        ..Suspension::default()
    })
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
            format!(
                "SELECT
                     CAST(COALESCE(s.manual_paused, FALSE) AS UNSIGNED) AS manual,
                     s.manual_revision AS revision,
                     CAST(COALESCE(s.legacy_paused, FALSE) AS UNSIGNED) AS legacy,
                     {TECHNICAL} AS technical,
                     CAST(COALESCE(s.settings_unapplied, FALSE) AS UNSIGNED) AS settings_unapplied,
                     CAST(COALESCE(s.bundle_unapplied, FALSE) AS UNSIGNED) AS bundle_unapplied
                 FROM (SELECT 1 AS id) AS scope
                 LEFT JOIN connector_cutover_pause p ON p.id = scope.id
                 LEFT JOIN connector_suspensions s
                     ON s.insight_tenant_id = ? AND s.connector = ? AND s.source_id = ?"
            ),
            [
                tenant.id().into(),
                instance.connector.as_str().into(),
                instance.source_id.as_str().into(),
            ],
        ))
        .await?
        .ok_or_else(|| sea_orm::DbErr::RecordNotFound("connector suspension".to_owned()))?;
    Ok(Suspension {
        revision: row.try_get("", "revision")?,
        tenant: cluster.suspended_tenants.contains(&tenant.id()),
        settings_unapplied: row.try_get::<u64>("", "settings_unapplied")? != 0,
        ..flags(&row)?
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
    fn each_pause_has_one_cause_in_the_order_the_admin_sees_them() {
        for (manual, legacy, technical, tenant, causes) in [
            (false, false, false, false, vec![]),
            (true, false, false, false, vec![PauseCause::Admin]),
            (false, true, false, false, vec![PauseCause::Operator]),
            (false, false, true, false, vec![PauseCause::Upgrade]),
            (false, false, false, true, vec![PauseCause::Operator]),
            (
                true,
                true,
                true,
                true,
                vec![PauseCause::Operator, PauseCause::Upgrade, PauseCause::Admin],
            ),
        ] {
            let suspension = Suspension {
                manual,
                legacy,
                technical,
                tenant,
                ..Suspension::default()
            };

            assert_eq!(suspension.causes(), causes, "{suspension:?}");
            assert_eq!(suspension.expected(), !causes.is_empty(), "{suspension:?}");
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

    #[test]
    fn unapplied_settings_leave_the_status_to_the_check_and_offer_no_resume() {
        use chrono::Utc;

        use crate::domain::connector_status::{
            Action, Check, Decision, Failure, Job, Status, decide,
        };

        let now = Utc::now();
        let refused = "The connection check failed.";
        let failing = Status::Failing {
            reason: refused.to_owned(),
            of: Failure::Settings,
        };
        for (manual, check, status, actions) in [
            (
                false,
                Check::Waiting { saved_at: now },
                Status::Checking,
                vec![Action::Pause],
            ),
            (
                false,
                Check::Failed {
                    part: None,
                    reason: refused,
                },
                failing.clone(),
                vec![Action::Pause],
            ),
            (
                true,
                Check::Failed {
                    part: None,
                    reason: refused,
                },
                failing,
                vec![Action::Resume],
            ),
            (
                true,
                Check::Passed,
                Status::Paused {
                    cause: PauseCause::Admin,
                },
                vec![Action::Resume],
            ),
        ] {
            let suspension = Suspension {
                manual,
                settings_unapplied: true,
                ..Suspension::default()
            };
            let job = Job::Scheduled {
                suspended: suspension.expected(),
            };

            assert_eq!(
                decide(check, job, &suspension.causes(), &[], now),
                Decision { status, actions },
                "{suspension:?} {check:?}"
            );
        }
    }
}
