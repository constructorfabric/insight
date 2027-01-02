use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use chrono::Utc;
use uuid::Uuid;

use super::{AlertJobs, repair};
use crate::v3::api::{Alerts, AppState};
use crate::v3::chat::ChatClient;
use crate::v3::domain::access::TenantId;
use crate::v3::domain::alerts::condition::{Condition, Witness};
use crate::v3::domain::alerts::delivery::{
    Delivered, DeliveryJob, Message, Provider, Receipt, SendError,
};
use crate::v3::domain::alerts::evaluation::{Evaluated, EvaluationJob, Skipped};
use crate::v3::domain::alerts::rule::{
    AlertName, AlertRule, AlertStore as _, Notification, NotificationStatus, Recorded, Recording,
    RuleSpec, Write,
};
use crate::v3::domain::alerts::schedule::RuleKey;
use crate::v3::domain::alerts::{Destinations, Limits, Outcome};
use crate::v3::domain::definition::DefinitionId;
use crate::v3::store::Tenants as _;
use crate::v3::store::alert_schedule::memory::{MemoryDeliveries, MemorySchedule};
use crate::v3::store::alert_schedule::{Checks as _, Sends as _};
use crate::v3::store::alerts::memory::MemoryAlerts;
use crate::v3::store::definitions::memory::MemoryDefinitions;

type R = Result<(), Box<dyn std::error::Error>>;

const TENANT_A: TenantId = TenantId::TEST;

fn tenant_b() -> TenantId {
    TenantId::new(Uuid::from_u128(0xb)).unwrap_or_else(|| panic!("not nil"))
}

#[derive(Debug, Default)]
struct Counting(AtomicUsize);

#[async_trait]
impl Provider for Counting {
    async fn send(&self, _message: &Message) -> Result<Receipt, SendError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Receipt("sent".to_owned()))
    }
}

struct Fixture {
    state: Arc<AppState>,
    store: Arc<MemoryAlerts>,
    schedule: Arc<MemorySchedule>,
    deliveries: Arc<MemoryDeliveries>,
    sent: Arc<Counting>,
}

fn fixture() -> Fixture {
    let store = Arc::new(MemoryAlerts::new());
    let schedule = Arc::new(MemorySchedule::new());
    let deliveries = Arc::new(MemoryDeliveries::new());
    let sent = Arc::new(Counting::default());
    let client = insight_clickhouse::Client::new(insight_clickhouse::Config::new(
        "http://127.0.0.1:9",
        "insight",
    ));
    let state = AppState::new(
        crate::v3::domain::query::metric_query::Warehouse::for_tests(
            client,
            crate::v3::domain::query::metric_query::People::new("identity"),
        ),
        Arc::new(MemoryDefinitions::new()),
        ChatClient::keyless(),
        crate::v3::store::identity::IdentityClient::fixed(true),
        crate::v3::api::Datasets::offline("http://127.0.0.1:9"),
        crate::v3::store::catalog::Catalog::fixed(Vec::new()),
    )
    .with_alerts(Alerts {
        store: store.clone(),
        tenants: store.clone(),
        schedule: schedule.clone(),
        deliveries: deliveries.clone(),
        providers: BTreeMap::from([("ops".to_owned(), sent.clone() as Arc<dyn Provider>)]),
        limits: Limits::default(),
        destinations: Destinations::new(BTreeMap::from([("ops".to_owned(), "discord".to_owned())])),
    });

    Fixture {
        state: Arc::new(state),
        store,
        schedule,
        deliveries,
        sent,
    }
}

async fn rule_of(store: &MemoryAlerts, tenant: TenantId, enabled: bool) -> AlertRule {
    store
        .scoped(tenant)
        .create(
            Write {
                spec: RuleSpec {
                    name: AlertName::parse("Open pull requests")
                        .unwrap_or_else(|error| panic!("{error}")),
                    metric: DefinitionId::parse("prs-open")
                        .unwrap_or_else(|error| panic!("{error}")),
                    condition: Condition::one_above("total", 10),
                    context_columns: Vec::new(),
                    range: None,
                    interval_secs: 3600,
                    destination: "ops".to_owned(),
                },
                enabled,
                actor: None,
            },
            u64::MAX,
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"))
}

async fn owed_of(store: &MemoryAlerts, tenant: TenantId) -> Notification {
    let rule = rule_of(store, tenant, true).await;
    let recorded = store
        .scoped(tenant)
        .record(Recording {
            rule_id: rule.id,
            revision: rule.revision,
            outcome: Outcome::Valid {
                breached: true,
                witness: Witness::one_value("total", serde_json::json!(42), true),
            },
            metric_name: None,
            evaluated_at: Utc::now(),
        })
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let Recorded::Accepted(accepted) = recorded else {
        panic!("the breach is recorded");
    };

    accepted
        .notification
        .unwrap_or_else(|| panic!("the breach owes a notification"))
}

#[tokio::test]
async fn reconciling_schedules_each_tenants_enabled_rules_under_that_tenant() {
    let fixture = fixture();
    let rule_a = rule_of(&fixture.store, TENANT_A, true).await;
    let rule_b = rule_of(&fixture.store, tenant_b(), true).await;
    let off_b = rule_of(&fixture.store, tenant_b(), false).await;

    repair(&fixture.state).await;

    let mut held = fixture.schedule.keys();
    held.sort();
    let mut expected = vec![
        RuleKey::of(TENANT_A, rule_a.id),
        RuleKey::of(tenant_b(), rule_b.id),
    ];
    expected.sort();
    assert_eq!(held, expected, "a disabled rule {} has no checks", off_b.id);
    for scheduled in fixture.schedule.entries() {
        assert_eq!(
            Some(scheduled.job.tenant),
            scheduled.key().tenant,
            "a check runs as the tenant of its key"
        );
    }
}

#[tokio::test]
async fn reconciling_keeps_another_tenants_checks_and_drops_the_untenanted_ones() {
    let fixture = fixture();
    let rule_b = rule_of(&fixture.store, tenant_b(), true).await;
    let gone_a = Uuid::now_v7();
    fixture.schedule.hold_untenanted(rule_b.id);
    fixture
        .state
        .alert_schedule()
        .unwrap_or_else(|| panic!("alerts are on"))
        .upsert(crate::v3::domain::alerts::schedule::Scheduled {
            job: EvaluationJob {
                tenant: TENANT_A,
                rule_id: gone_a,
                revision: 1,
            },
            every_secs: 60,
        })
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    repair(&fixture.state).await;

    assert_eq!(
        fixture.schedule.keys(),
        [RuleKey::of(tenant_b(), rule_b.id)],
        "B's rule stays; A's deleted rule and the untenanted key go"
    );
}

#[tokio::test]
async fn reconciling_queues_each_owed_notification_as_its_tenant() {
    let fixture = fixture();
    let owed_a = owed_of(&fixture.store, TENANT_A).await;
    let owed_b = owed_of(&fixture.store, tenant_b()).await;

    repair(&fixture.state).await;

    let mut queued = fixture.deliveries.queued_by_tenant();
    queued.sort();
    let mut expected = vec![(TENANT_A, owed_a.id), (tenant_b(), owed_b.id)];
    expected.sort();
    assert_eq!(queued, expected);
}

#[tokio::test]
async fn a_check_of_tenant_a_never_reads_the_rule_of_tenant_b() -> R {
    let fixture = fixture();
    let rule_b = rule_of(&fixture.store, tenant_b(), true).await;
    let jobs = AlertJobs(fixture.state.clone());

    let evaluated = jobs
        .evaluate(EvaluationJob {
            tenant: TENANT_A,
            rule_id: rule_b.id,
            revision: rule_b.revision,
        })
        .await?;

    assert!(
        matches!(evaluated, Evaluated::Skipped(Skipped::RuleMissing)),
        "{evaluated:?}"
    );
    let untouched = fixture
        .store
        .of(tenant_b())
        .get(rule_b.id)
        .await?
        .unwrap_or_else(|| panic!("B's rule stays"));
    assert_eq!(untouched.state, rule_b.state, "B's rule was not checked");
    Ok(())
}

#[tokio::test]
async fn a_send_of_tenant_a_never_notifies_for_tenant_b() -> R {
    let fixture = fixture();
    let owed_b = owed_of(&fixture.store, tenant_b()).await;
    let jobs = AlertJobs(fixture.state.clone());

    let delivered = jobs
        .deliver(
            DeliveryJob {
                tenant: TENANT_A,
                notification_id: owed_b.id,
            },
            1,
            3,
        )
        .await?;

    assert!(matches!(delivered, Delivered::Skipped), "{delivered:?}");
    assert_eq!(fixture.sent.0.load(Ordering::SeqCst), 0, "nothing was sent");
    let still_owed = fixture
        .store
        .of(tenant_b())
        .notification(owed_b.id)
        .await?
        .unwrap_or_else(|| panic!("B's notification stays"));
    assert_eq!(still_owed.status, NotificationStatus::Pending);
    Ok(())
}

#[tokio::test]
async fn a_send_of_tenant_b_notifies_for_tenant_b() -> R {
    let fixture = fixture();
    let owed_b = owed_of(&fixture.store, tenant_b()).await;
    let jobs = AlertJobs(fixture.state.clone());

    let delivered = jobs
        .deliver(
            DeliveryJob {
                tenant: tenant_b(),
                notification_id: owed_b.id,
            },
            1,
            3,
        )
        .await?;

    assert!(
        matches!(delivered, Delivered::Attempted(_)),
        "{delivered:?}"
    );
    assert_eq!(fixture.sent.0.load(Ordering::SeqCst), 1);
    Ok(())
}
