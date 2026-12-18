use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;
use rdkafka::ClientConfig;
use rdkafka::admin::{AdminClient, AdminOptions, NewTopic, TopicReplication};
use rdkafka::client::DefaultClientContext;
use rdkafka::producer::{FutureProducer, FutureRecord};
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::envelope::{Envelope, Event, MissingTenant, TenantId};

pub const DEFAULT_TOPIC: &str = "insight.audit.events";
pub const DEFAULT_RETENTION_MS: u64 = 604_800_000;
pub const DEFAULT_REPLICATION_FACTOR: i32 = 1;

const TOPIC_PARTITIONS: i32 = 1;
const SEND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const TOPIC_CREATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const MESSAGE_TIMEOUT_MS: &str = "5000";
const QUEUE_DEPTH: usize = 1024;

/// Producer settings. `retention_ms` and `replication_factor` apply when the producer creates the topic.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuditConfig {
    /// Redpanda bootstrap servers. Empty disables the producer.
    pub brokers: String,
    pub topic: String,
    /// `retention.ms` of a new topic. `0` keeps the cluster default.
    pub retention_ms: u64,
    pub replication_factor: i32,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            brokers: String::new(),
            topic: DEFAULT_TOPIC.to_owned(),
            retention_ms: DEFAULT_RETENTION_MS,
            replication_factor: DEFAULT_REPLICATION_FACTOR,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("audit replication_factor must be 1 or more, got {0}")]
    ReplicationFactor(i32),
    #[error("audit producer for brokers '{brokers}' did not build: {source}")]
    Producer {
        brokers: String,
        source: rdkafka::error::KafkaError,
    },
}

/// One message as the producer sends it.
#[derive(Debug, Clone)]
pub struct Record {
    pub key: String,
    pub payload: Vec<u8>,
}

impl Record {
    fn encode(envelope: &Envelope) -> serde_json::Result<Self> {
        Ok(Self {
            key: envelope.key(),
            payload: serde_json::to_vec(envelope)?,
        })
    }

    /// # Errors
    /// The payload is not a v1 envelope.
    pub fn envelope(&self) -> serde_json::Result<Envelope> {
        serde_json::from_slice(&self.payload)
    }
}

#[derive(Debug, Clone, Copy)]
enum DropReason {
    MissingTenant,
    Serialization,
    QueueFull,
    Delivery,
}

impl DropReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::MissingTenant => "missing_tenant",
            Self::Serialization => "serialization",
            Self::QueueFull => "queue_full",
            Self::Delivery => "delivery",
        }
    }
}

#[derive(Debug, Clone)]
struct DropCounter {
    service: &'static str,
    counter: Counter<u64>,
}

impl DropCounter {
    fn new(service: &'static str) -> Self {
        let counter = opentelemetry::global::meter("insight.audit")
            .u64_counter("insight_audit_dropped_total")
            .with_description("Audit events not sent to the audit topic, by reason")
            .build();
        Self { service, counter }
    }

    fn add(&self, reason: DropReason) {
        self.counter.add(
            1,
            &[
                KeyValue::new("service", self.service),
                KeyValue::new("reason", reason.as_str()),
            ],
        );
    }
}

/// Fire-and-forget audit producer. `emit` never blocks and never fails the caller.
#[derive(Debug, Clone)]
pub struct Emitter {
    service: &'static str,
    tx: Option<mpsc::Sender<Record>>,
    dropped: DropCounter,
}

impl Emitter {
    /// Starts the producer task on the current Tokio runtime.
    ///
    /// # Errors
    /// The config is not valid or the Kafka client does not build.
    pub fn start(service: &'static str, cfg: &AuditConfig) -> Result<Self, StartError> {
        let dropped = DropCounter::new(service);
        if cfg.replication_factor < 1 {
            return Err(StartError::ReplicationFactor(cfg.replication_factor));
        }
        if cfg.brokers.trim().is_empty() {
            tracing::warn!(
                service,
                "Audit producer is off: no brokers are set. Audit events go to the structured log only."
            );
            return Ok(Self {
                service,
                tx: None,
                dropped,
            });
        }

        let producer: FutureProducer = ClientConfig::new()
            .set("bootstrap.servers", &cfg.brokers)
            .set("message.timeout.ms", MESSAGE_TIMEOUT_MS)
            .set("acks", "1")
            .create()
            .map_err(|source| StartError::Producer {
                brokers: cfg.brokers.clone(),
                source,
            })?;

        let (tx, rx) = mpsc::channel::<Record>(QUEUE_DEPTH);
        tokio::spawn(send_loop(producer, cfg.clone(), rx, dropped.clone()));
        tracing::info!(service, brokers = %cfg.brokers, topic = %cfg.topic, "Audit producer started.");
        Ok(Self {
            service,
            tx: Some(tx),
            dropped,
        })
    }

    /// An emitter that sends nothing.
    #[must_use]
    pub fn disabled(service: &'static str) -> Self {
        Self {
            service,
            tx: None,
            dropped: DropCounter::new(service),
        }
    }

    /// An emitter that hands each record to the returned receiver instead of Redpanda.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn recording(service: &'static str) -> (Self, mpsc::Receiver<Record>) {
        let (tx, rx) = mpsc::channel(QUEUE_DEPTH);
        let emitter = Self {
            service,
            tx: Some(tx),
            dropped: DropCounter::new(service),
        };
        (emitter, rx)
    }

    pub fn emit(&self, event: Event) {
        let Some(tx) = &self.tx else { return };
        let action = event.action().as_str();
        let envelope = event.into_envelope(self.service, uuid::Uuid::now_v7(), chrono::Utc::now());
        let record = match Record::encode(&envelope) {
            Ok(record) => record,
            Err(e) => {
                self.dropped.add(DropReason::Serialization);
                tracing::warn!(target: "audit", error = %e, action, "Audit event serialization failed. The event is dropped.");
                return;
            }
        };
        if let Err(e) = tx.try_send(record) {
            self.dropped.add(DropReason::QueueFull);
            tracing::warn!(target: "audit", error = %e, action, "Audit queue is full. The event is dropped.");
        }
    }

    /// Emits the event of `build` when `tenant` names a tenant; otherwise refuses it.
    pub fn emit_for<T>(&self, tenant: T, build: impl FnOnce(TenantId) -> Event)
    where
        T: TryInto<TenantId, Error = MissingTenant>,
    {
        match tenant.try_into() {
            Ok(tenant) => self.emit(build(tenant)),
            Err(MissingTenant) => self.refuse(),
        }
    }

    fn refuse(&self) {
        if self.tx.is_none() {
            return;
        }
        self.dropped.add(DropReason::MissingTenant);
        tracing::warn!(target: "audit", service = self.service, "Audit event has no tenant. The event is refused.");
    }
}

async fn send_loop(
    producer: FutureProducer,
    cfg: AuditConfig,
    mut rx: mpsc::Receiver<Record>,
    dropped: DropCounter,
) {
    // INVARIANT: create the topic before the first send. A send to a missing topic can auto-create it with cluster defaults.
    ensure_topic(&cfg).await;
    let topic = cfg.topic;
    while let Some(record) = rx.recv().await {
        let message = FutureRecord::to(&topic)
            .key(&record.key)
            .payload(&record.payload);
        if let Err((e, _)) = producer.send(message, SEND_TIMEOUT).await {
            dropped.add(DropReason::Delivery);
            tracing::warn!(target: "audit", error = %e, topic, "Audit event delivery failed. The event is dropped.");
        }
    }
}

async fn ensure_topic(cfg: &AuditConfig) {
    let admin: AdminClient<DefaultClientContext> = match ClientConfig::new()
        .set("bootstrap.servers", &cfg.brokers)
        .create()
    {
        Ok(admin) => admin,
        Err(e) => {
            tracing::warn!(error = %e, "Audit admin client did not build. The topic check is skipped.");
            return;
        }
    };

    let retention = cfg.retention_ms.to_string();
    let mut topic = NewTopic::new(
        &cfg.topic,
        TOPIC_PARTITIONS,
        TopicReplication::Fixed(cfg.replication_factor),
    );
    if cfg.retention_ms > 0 {
        topic = topic.set("retention.ms", &retention);
    }

    let options = AdminOptions::new().request_timeout(Some(TOPIC_CREATE_TIMEOUT));
    match admin.create_topics([&topic], &options).await {
        Ok(results) => match results.into_iter().next() {
            Some(Ok(_)) => tracing::info!(
                topic = %cfg.topic,
                retention_ms = cfg.retention_ms,
                replication_factor = cfg.replication_factor,
                "Audit topic created."
            ),
            Some(Err((_, rdkafka::types::RDKafkaErrorCode::TopicAlreadyExists))) => {
                tracing::debug!(topic = %cfg.topic, "Audit topic exists. Its settings stay as they are.");
            }
            other => {
                tracing::warn!(?other, topic = %cfg.topic, "Audit topic create returned an unexpected result.");
            }
        },
        Err(e) => tracing::warn!(error = %e, topic = %cfg.topic, "Audit topic create failed."),
    }
}

#[cfg(test)]
#[path = "producer_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "live_tests.rs"]
mod live_tests;
