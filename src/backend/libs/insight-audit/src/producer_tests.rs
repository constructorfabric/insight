use std::error::Error;

use super::*;
use crate::envelope::{Action, Actor, Outcome, Target};

type R = Result<(), Box<dyn Error>>;

const TENANT_A: &str = "00000000-0000-4000-8000-00000000000a";
const TENANT_B: &str = "00000000-0000-4000-8000-00000000000b";

fn login(tenant: TenantId, person: &str) -> Event {
    Event::new(
        tenant,
        Action::Login,
        Outcome::Success,
        Actor::person(person),
        Target::new("session", format!("session-of-{person}")),
    )
}

#[tokio::test]
async fn each_tenant_gets_its_own_key_and_tenant_on_the_wire() -> R {
    let (emitter, mut records) = Emitter::recording("authenticator");
    let a = TenantId::parse(TENANT_A)?;
    let b = TenantId::parse(TENANT_B)?;

    emitter.emit(login(a, "alice"));
    emitter.emit(login(b, "bob"));
    emitter.emit(login(a, "carol"));
    drop(emitter);

    let mut seen = Vec::new();
    while let Some(record) = records.recv().await {
        let envelope = record.envelope()?;
        assert_eq!(
            record.key,
            envelope.tenant_id.to_string(),
            "the message key is the tenant of its own event"
        );
        seen.push((record.key, envelope.actor.id, envelope.target.id));
    }
    assert_eq!(
        seen,
        vec![
            (
                TENANT_A.to_owned(),
                "alice".to_owned(),
                "session-of-alice".to_owned()
            ),
            (
                TENANT_B.to_owned(),
                "bob".to_owned(),
                "session-of-bob".to_owned()
            ),
            (
                TENANT_A.to_owned(),
                "carol".to_owned(),
                "session-of-carol".to_owned()
            ),
        ],
        "no event takes the tenant of another"
    );
    Ok(())
}

#[tokio::test]
async fn an_event_without_a_tenant_never_reaches_the_topic() -> R {
    let (emitter, mut records) = Emitter::recording("authenticator");
    let b = TenantId::parse(TENANT_B)?;

    for missing in ["", "00000000-0000-0000-0000-000000000000", "garbage"] {
        emitter.emit_for(missing, |tenant| login(tenant, "nobody"));
    }
    emitter.emit_for(uuid::Uuid::nil(), |tenant| login(tenant, "nobody"));
    emitter.emit_for(TENANT_A, |tenant| login(tenant, "alice"));
    emitter.emit(login(b, "bob"));
    drop(emitter);

    let mut keys = Vec::new();
    while let Some(record) = records.recv().await {
        keys.push(record.key);
    }
    assert_eq!(keys, vec![TENANT_A.to_owned(), TENANT_B.to_owned()]);
    Ok(())
}

#[test]
fn a_disabled_emitter_sends_nothing_and_does_not_panic() -> R {
    let emitter = Emitter::disabled("authenticator");
    emitter.emit(login(TenantId::parse(TENANT_A)?, "alice"));
    emitter.emit_for("", |tenant| login(tenant, "nobody"));
    Ok(())
}

#[tokio::test]
async fn no_brokers_turns_the_producer_off() -> R {
    let emitter = Emitter::start("authenticator", &AuditConfig::default())?;
    assert!(emitter.tx.is_none());
    Ok(())
}

#[test]
fn a_replication_factor_below_one_is_refused() {
    for factor in [0, -1] {
        let cfg = AuditConfig {
            brokers: "redpanda:9092".to_owned(),
            replication_factor: factor,
            ..AuditConfig::default()
        };
        assert!(
            matches!(
                Emitter::start("authenticator", &cfg),
                Err(StartError::ReplicationFactor(f)) if f == factor
            ),
            "should refuse replication_factor {factor}"
        );
    }
}

#[test]
fn the_defaults_keep_audit_events_for_seven_days() {
    let cfg = AuditConfig::default();
    assert_eq!(cfg.topic, "insight.audit.events");
    assert_eq!(cfg.retention_ms, 604_800_000, "seven days");
    assert_eq!(cfg.replication_factor, 1);
}
