use std::error::Error;
use std::time::Duration;

use rdkafka::ClientConfig;
use rdkafka::admin::{AdminClient, AdminOptions, ResourceSpecifier};
use rdkafka::client::DefaultClientContext;
use rdkafka::consumer::{BaseConsumer, Consumer as _};
use rdkafka::message::Message as _;

use crate::envelope::{Action, Actor, Event, Outcome, Target, TenantId};
use crate::producer::{AuditConfig, Emitter};

type BoxError = Box<dyn Error + Send + Sync>;
type R = Result<(), BoxError>;

const ENV_VAR: &str = "INTEGRATION_TESTS_REDPANDA_BROKERS";
const TENANT_A: &str = "00000000-0000-4000-8000-00000000000a";
const TENANT_B: &str = "00000000-0000-4000-8000-00000000000b";
const WAIT: Duration = Duration::from_secs(20);
const GRACE: Duration = Duration::from_secs(2);

fn login(tenant: &str, person: &str) -> Result<Event, BoxError> {
    Ok(Event::new(
        TenantId::parse(tenant)?,
        Action::Login,
        Outcome::Success,
        Actor::person(person),
        Target::new("session", person),
    ))
}

async fn topic_config(brokers: &str, topic: &str, name: &str) -> Result<String, BoxError> {
    let admin: AdminClient<DefaultClientContext> = ClientConfig::new()
        .set("bootstrap.servers", brokers)
        .create()?;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let described = admin
            .describe_configs([&ResourceSpecifier::Topic(topic)], &AdminOptions::new())
            .await?;
        if let Some(Ok(resource)) = described.into_iter().next()
            && let Some(value) = resource.get(name).and_then(|entry| entry.value.clone())
        {
            return Ok(value);
        }
        if tokio::time::Instant::now() > deadline {
            return Err(format!("topic {topic} has no {name}").into());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn consume(brokers: &str, topic: &str, expected: usize) -> Result<Vec<(String, String)>, BoxError> {
    let consumer: BaseConsumer = ClientConfig::new()
        .set("bootstrap.servers", brokers)
        .set("group.id", format!("audit-live-{}", uuid::Uuid::now_v7()))
        .set("auto.offset.reset", "earliest")
        .create()?;
    consumer.subscribe(&[topic])?;

    let mut deadline = std::time::Instant::now() + WAIT;
    let mut seen = Vec::new();
    while std::time::Instant::now() < deadline {
        let Some(message) = consumer.poll(Duration::from_millis(500)) else {
            continue;
        };
        let message = message?;
        let key = String::from_utf8(message.key().unwrap_or_default().to_vec())?;
        let payload = message.payload().unwrap_or_default();
        let envelope: crate::Envelope = serde_json::from_slice(payload)?;
        assert_eq!(
            key,
            envelope.tenant_id.to_string(),
            "the key is the tenant of the event"
        );
        seen.push((key, envelope.actor.id));
        if seen.len() == expected {
            deadline = std::time::Instant::now() + GRACE;
        }
    }
    Ok(seen)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a live Redpanda; set INTEGRATION_TESTS_REDPANDA_BROKERS to enable"]
async fn the_producer_creates_the_topic_from_config_and_keys_each_event_by_its_tenant() -> R {
    let Ok(brokers) = std::env::var(ENV_VAR) else {
        return Ok(());
    };
    let topic = format!("insight.audit.events.live-{}", uuid::Uuid::now_v7());
    let cfg = AuditConfig {
        brokers: brokers.clone(),
        topic: topic.clone(),
        retention_ms: 3_600_000,
        replication_factor: 1,
    };

    let emitter = Emitter::start("authenticator", &cfg)?;
    assert_eq!(
        topic_config(&brokers, &topic, "retention.ms").await?,
        "3600000"
    );

    emitter.emit(login(TENANT_A, "alice")?);
    emitter.emit(login(TENANT_B, "bob")?);
    emitter.emit_for("", |tenant| {
        Event::new(
            tenant,
            Action::Login,
            Outcome::Failure,
            Actor::anonymous(),
            Target::new("session", ""),
        )
    });
    emitter.emit(login(TENANT_A, "carol")?);

    let mut seen = tokio::task::spawn_blocking(move || consume(&brokers, &topic, 3)).await??;
    seen.sort();
    assert_eq!(
        seen,
        vec![
            (TENANT_A.to_owned(), "alice".to_owned()),
            (TENANT_A.to_owned(), "carol".to_owned()),
            (TENANT_B.to_owned(), "bob".to_owned()),
        ],
        "each tenant gets only its own events, and no event without a tenant arrives"
    );
    Ok(())
}
