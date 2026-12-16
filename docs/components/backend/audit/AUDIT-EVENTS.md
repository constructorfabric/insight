# Audit events

Backend services publish audit events to the Redpanda topic `insight.audit.events`. The Rust crate `insight-audit` (`src/backend/libs/insight-audit`) holds the envelope, the action catalogue and the producer. Every service that emits audit events uses this crate.

No consumer reads the topic yet. There is no audit store and no read API. The structured `target: "audit"` log lines stay the record that operators read.

## Envelope v1

Each message is one JSON object. The schema name is `insight.audit.event.v1`. A change that breaks a reader gets a new schema name. An earlier authenticator emitter used the same name with a flat shape. No consumer read it, so this shape replaces it.

| Field | Type | Required | Meaning |
|---|---|---|---|
| `schema` | string | yes | Always `insight.audit.event.v1`. |
| `event_id` | UUIDv7 | yes | The unique id of the event. |
| `timestamp` | RFC 3339 UTC, milliseconds | yes | The time the service built the event. |
| `tenant_id` | UUID | yes | The tenant of the event. Never empty and never the nil UUID. |
| `service` | string | yes | The service that emitted the event, for example `authenticator`. |
| `category` | string | yes | The group of the action. See the action catalogue. |
| `action` | string | yes | What happened. See the action catalogue. |
| `outcome` | `success` or `failure` | yes | The result of the action. |
| `actor.type` | `person`, `service`, `idp` or `anonymous` | yes | The kind of subject that did the action. |
| `actor.id` | string | yes | Person id, service name or IdP issuer. Empty for `anonymous`. A service actor taken from a request token has the service subject id. |
| `actor.ip` | string | no | The client address, when the service knows it. |
| `actor.user_agent` | string | no | The client user agent, when the service knows it. |
| `impersonator` | object or `null` | yes | The real person behind a view-as session: `{ "person_id": "..." }`. `null` when the service does not know of one. |
| `target.type` | string | yes | The kind of object the action changed or used, for example `session`, `api_token`, `service_token`, `mcp_connection`. |
| `target.id` | string | yes | The id of that object. Empty when no object exists, for example a refused sign-in. |
| `request_id` | string | yes | The `X-Correlation-Id` of the request. The `event_id` when the request has none. |
| `details` | object | yes | Action-specific fields. `{}` when there are none. |

In a view-as session, `actor` is the person the session acts as, and `impersonator` is the real person. Only events built from the session record can name the impersonator. The gateway JWT has no impersonator claim yet, so events built from a request token (API token create and revoke, admin session revoke) have `impersonator: null` also in a view-as session.

Synthetic example:

```json
{
  "schema": "insight.audit.event.v1",
  "event_id": "0193f1a2-7b5c-7d00-8a00-000000000001",
  "timestamp": "2026-01-02T03:04:05.678Z",
  "tenant_id": "00000000-0000-4000-8000-00000000000a",
  "service": "authenticator",
  "category": "auth",
  "action": "login",
  "outcome": "success",
  "actor": { "type": "person", "id": "person-1", "ip": "192.0.2.1", "user_agent": "agent/1" },
  "impersonator": null,
  "target": { "type": "session", "id": "session-1" },
  "request_id": "req-1",
  "details": { "idp_sub": "subject-1" }
}
```

## Message key and tenant rule

The message key is `tenant_id`. All events of one tenant go to one partition in order.

An event without a tenant does not reach the topic:

- `Event::new` takes a `TenantId`. A `TenantId` cannot be empty or nil, so the compiler refuses an event without one.
- `Emitter::emit_for` takes a raw tenant (a string, a UUID or a `SecurityContext`). It refuses the event when the value is empty, nil or not a UUID. The refusal increments the drop counter with `reason="missing_tenant"`.

The authenticator logs these sign-in failures only, because they have no tenant: an unknown `Host`, and a token sign-in with a token that does not resolve. A back-channel logout sends one event for each tenant that lost a session, with the count of that tenant only. When no session ends, it sends one event only for an issuer bound to a tenant (`idp.hosts`). These failures do not reach `emit_for`, so the drop counter does not count them.

## Action catalogue

| Action | Category | Service | Target type | Meaning |
|---|---|---|---|---|
| `login` | `auth` | authenticator | `session` | A sign-in through the IdP or an API token. `failure` for each refusal that has a tenant. |
| `logout` | `auth` | authenticator | `session` | The user signed out. |
| `session_refresh` | `auth` | authenticator | `session` | The session credential rotated. |
| `session_revoke` | `auth` | authenticator | `session` | One session or all sessions of a person were revoked, by the person or by an admin. |
| `back_channel_logout` | `auth` | authenticator | `session` | The IdP ended the sessions of a user. One event for each tenant that lost a session. |
| `idp_refresh_invalid_grant` | `auth` | authenticator | `session` | The IdP refused the refresh grant. The session was revoked. |
| `service_token_issued` | `auth` | authenticator | `service_token` | A platform service received a token for a tenant. |
| `mcp_authorization` | `auth` | authenticator | `mcp_connection` | A user approved or denied an MCP client. |
| `mcp_token_issued` | `auth` | authenticator | `mcp_connection`, `api_token` | An MCP access token was issued. |
| `mcp_token_refreshed` | `auth` | authenticator | `mcp_connection` | An MCP refresh token was rotated. |
| `api_token_created` | `auth` | authenticator | `api_token` | A personal API token was created. |
| `api_token_revoked` | `auth` | authenticator | `api_token` | A personal API token was revoked. |

To add an action, add a variant to `insight_audit::Action`, give it a category, and add a row to this table. Do not rename or reuse a wire name.

## Producer

`insight_audit::Emitter` is fire-and-forget:

- `emit` builds the envelope and puts it in a bounded queue (1024 events). It never blocks and never returns an error.
- A full queue, a serialization error, a failed delivery or a refused tenant drops the event. The counter `insight_audit_dropped_total{service, reason}` counts each drop while the producer is on.
- The producer sends one event at a time. When the broker is down, each send waits up to 5 s, so the queue can fill and drop events.
- The producer sends with `acks=1` and a 5 s delivery timeout.
- Empty `brokers` turns the producer off. Events then stay in the structured log only.

Before the first send, the producer tries to create the topic with one partition and the configured retention and replication factor. The attempt waits up to 10 s. When the topic exists, the producer does not change it. When the attempt fails, the producer logs a warning and sends anyway. A broker that auto-creates topics then uses its own defaults. Check the topic settings after the first deploy.

## Topic settings

| Umbrella value | Default | Service config | Meaning |
|---|---|---|---|
| `redpanda.brokers` | (required) | `audit.brokers` | The Redpanda bootstrap servers. |
| `audit.topicRetentionMs` | `86400000` (1 day) | `audit.retention_ms` | `retention.ms` of a new topic. `0` keeps the cluster default. |
| `audit.topicReplicationFactor` | `1` | `audit.replication_factor` | The replication factor of a new topic. Must be 1 or more. |

The one-day retention limits the disk use while no consumer reads the topic. Events older than that are lost.

A change to these values does not alter a topic that exists. To change the retention of an existing topic, run `rpk topic alter-config insight.audit.events --set retention.ms=<ms>`. To change the replication factor of an existing topic, recreate the topic.
