//! Audit events for the platform Redpanda topic `insight.audit.events`.
//!
//! Build an [`Event`] for a [`TenantId`] and pass it to [`Emitter::emit`].
//! The producer keys each message by tenant and never blocks the caller.

mod context;
mod envelope;
mod producer;

pub use envelope::{
    Action, Actor, Category, Envelope, Event, Impersonator, MissingTenant, Outcome, SCHEMA,
    SubjectType, Target, TenantId,
};
pub use producer::{
    AuditConfig, DEFAULT_REPLICATION_FACTOR, DEFAULT_RETENTION_MS, DEFAULT_TOPIC, Emitter, Record,
    StartError,
};
