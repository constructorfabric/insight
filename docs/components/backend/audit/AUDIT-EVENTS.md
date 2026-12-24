# Audit events

Backend services publish audit events to the Redpanda topic `insight.audit.events`. The emitters are the authenticator (sign-in and tokens), identity-resolution, connectors, analytics (admin writes) and insight-v3-core (writes to metrics, dashboards, folders, datasets, alerts and scoring). The Rust crate `insight-audit` (`src/backend/libs/insight-audit`) holds the envelope, the action catalogue and the producer. Every service that emits audit events uses this crate.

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
| `category` | string | yes | The group of the action: `auth`, `admin` or `content`. See the action catalogue. |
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

In a view-as session, `actor` is the person the session acts as, and `impersonator` is the real person. The authenticator puts the real person in the RFC 8693 `act` claim of the gateway JWT: `"act": { "sub": "<person id>" }`. A session that is not a view-as session has no `act` claim. Events built from a request token read the claim with `Impersonator::from_context`. A token without the claim gives `impersonator: null`.

A service emits an admin event with `Emitter::emit_request`. The tenant, the actor and the impersonator come from the `SecurityContext` of the request, never from the request body. A service emits an admin event only after the write succeeds. A refused or failed request emits no event. A write that succeeds but changes nothing still emits one event, for example a correction where each account is already decided. An identity correction where no account is applied and at least one is refused emits one event with `outcome: failure`. The identity corrections put their counts, the `operations` journal id and each account key with its outcome in `details`. A merge also puts `source_person_id` in `details`. The journal id is `null` when the journal write failed.

insight-v3-core emits a `content` or `admin` event for each write through its REST API and its MCP tools, after the write succeeds. A write through an MCP tool has the person of the MCP token as `actor` and the `X-Correlation-Id` of the MCP request as `request_id`. The nightly scoring job emits as the `service` actor `insight-v3-core`, once for each tenant it scores.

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
| `role_created` | `admin` | identity-resolution | `role` | An admin created a role. |
| `role_deleted` | `admin` | identity-resolution | `role` | An admin deleted a role. |
| `person_role_created` | `admin` | identity-resolution | `person_role` | An admin gave a role to a person. |
| `person_role_deleted` | `admin` | identity-resolution | `person_role` | An admin removed a role from a person. |
| `visibility_created` | `admin` | identity-resolution | `visibility` | An admin added a visibility grant. |
| `visibility_deleted` | `admin` | identity-resolution | `visibility` | An admin removed a visibility grant. |
| `identity_bound` | `admin` | identity-resolution | `person` | An admin bound source accounts to a person. The target is the person of the first binding. |
| `identity_merged` | `admin` | identity-resolution | `person` | An admin merged a person into another person. |
| `identity_detached` | `admin` | identity-resolution | `person` | An admin detached source accounts into a new person. The target is the new person. |
| `identity_excluded` | `admin` | identity-resolution | `person` | An admin excluded source accounts from resolution. The target is the excluded-person sentinel id. |
| `schedule_saved` | `admin` | connectors | `connector_instance` | An admin saved the sync schedule of a connector instance. |
| `schedule_deleted` | `admin` | connectors | `connector_instance` | An admin deleted the sync schedule of a connector instance. |
| `schedule_suspension_saved` | `admin` | connectors | `connector_instance` | An admin suspended or resumed the schedule of a connector instance. |
| `schedule_resources_saved` | `admin` | connectors | `connector_instance` | An admin changed the resource overrides of a connector instance. |
| `sync_started` | `admin` | connectors | `connector_instance` | An admin started a sync. |
| `sync_cancelled` | `admin` | connectors | `connector_instance` | An admin cancelled a sync. |
| `connector_instance_created` | `admin` | connectors | `connector_instance` | An owner added a connector instance. The details hold the new Secret revision and the keys of the fields that the request sent, never their values. |
| `connector_instance_updated` | `admin` | connectors | `connector_instance` | An owner changed the display name or the fields of a connector instance. The details hold the new Secret revision and the keys of the fields that the merge patch sent, never their values. `renamed` is true when the patch sent `display_name`. |
| `connector_instance_deleted` | `admin` | connectors | `connector_instance` | An owner deleted a connector instance. |
| `ai_settings_saved` | `admin` | analytics | `ai_settings` | An admin saved the AI settings. |
| `ai_settings_deleted` | `admin` | analytics | `ai_settings` | An admin deleted the AI settings. |
| `ai_context_created` | `admin` | analytics | `ai_context` | An admin added a tenant-scope AI context entry. A person-scope entry emits no event. |
| `ai_context_updated` | `admin` | analytics | `ai_context` | An admin changed a tenant-scope AI context entry. |
| `ai_context_deleted` | `admin` | analytics | `ai_context` | An admin deleted a tenant-scope AI context entry. |
| `definition_created` | `content` | insight-v3-core | `metric`, `widget`, `dashboard` | A person created a metric, a widget or a dashboard, or duplicated a dashboard. A chat proposal (`POST /v1/chat`) emits one event for each item that it creates. A duplicate puts `duplicated_from` in `details`. |
| `definition_updated` | `content` | insight-v3-core | `metric`, `widget`, `dashboard` | A person replaced a definition, arranged a dashboard, or made a metric personal or not personal. A chat proposal emits one event for each item that it replaces. |
| `definition_deleted` | `content` | insight-v3-core | `metric`, `widget`, `dashboard` | A person deleted a definition. |
| `folder_created` | `content` | insight-v3-core | `folder` | A person created a dashboard folder. |
| `folder_updated` | `content` | insight-v3-core | `folder` | A person renamed a folder. |
| `folder_deleted` | `content` | insight-v3-core | `folder` | A person deleted a folder. |
| `folder_dashboard_added` | `content` | insight-v3-core | `folder` | A person put a dashboard in a folder. `details` holds `dashboard_id`. |
| `folder_dashboard_removed` | `content` | insight-v3-core | `folder` | A person took a dashboard out of a folder. `details` holds `dashboard_id`. |
| `grant_saved` | `content` | insight-v3-core | `metric`, `dashboard`, `folder` | A person shared an object. `details` holds the `grantee` and the `level`. |
| `grant_deleted` | `content` | insight-v3-core | `metric`, `dashboard`, `folder` | A person withdrew a grant. `details` holds the `grantee`. |
| `owner_transferred` | `content` | insight-v3-core | `dashboard`, `folder` | An admin gave an object to another person. `details` holds the previous owner `from` and the new owner `to`. |
| `dashboard_tags_saved` | `content` | insight-v3-core | `dashboard` | An admin set the tags of a dashboard. `details` holds the `tags`. |
| `pin_created` | `content` | insight-v3-core | `dashboard` | A person pinned a dashboard. |
| `pin_deleted` | `content` | insight-v3-core | `dashboard` | A person unpinned a dashboard. |
| `dataset_saved` | `admin` | insight-v3-core | `dataset` | A data writer declared or changed a dataset. |
| `dataset_deleted` | `admin` | insight-v3-core | `dataset` | A data writer removed a dataset. A removal that is already under way emits no event. |
| `dataset_records_ingested` | `admin` | insight-v3-core | `dataset` | A data writer sent a batch of records to a dataset, over REST or the MCP tool `put_records`. One event for each batch, with `received` and `stored` in `details`. A record sent alone to `POST /v1/raw-data` makes no event. |
| `alert_created` | `admin` | insight-v3-core | `alert` | An admin created an alert rule. `details` holds the `name` and the `revision`. |
| `alert_updated` | `admin` | insight-v3-core | `alert` | An admin replaced an alert rule. |
| `alert_deleted` | `admin` | insight-v3-core | `alert` | An admin deleted an alert rule. |
| `alert_enabled` | `admin` | insight-v3-core | `alert` | An admin enabled an alert rule. |
| `alert_disabled` | `admin` | insight-v3-core | `alert` | An admin disabled an alert rule. |
| `scoring_config_saved` | `admin` | insight-v3-core | `scoring_config` | An admin saved the scoring formula of a role. The target id is the role id. `details` holds the `version`. |
| `scoring_run_published` | `admin` | insight-v3-core | `scoring_run` | An admin or the nightly job published a scoring run. The nightly job is the `service` actor `insight-v3-core`. |
| `scoring_role_created` | `admin` | insight-v3-core | `scoring_role` | An admin created a scoring role. `details` holds `name` and `formula_id`. |
| `scoring_role_updated` | `admin` | insight-v3-core | `scoring_role` | An admin changed a scoring role. `details` holds the `name` and the `formula_id` after the change; a null `formula_id` means the role has no formula. |
| `scoring_role_deleted` | `admin` | insight-v3-core | `scoring_role` | An admin deleted a scoring role. |
| `scoring_rule_saved` | `admin` | insight-v3-core | `scoring_config` | An admin saved the rule that picks the main role of a person. `details` holds the saved rule: `id`, `source`, `field`, `cases` (`regex`, `role_id`) and `default_role_id`. |
| `scoring_person_role_saved` | `admin` | insight-v3-core | `person_role` | An admin set the main role or added a role of a person. The target id is the person id. |
| `scoring_person_role_deleted` | `admin` | insight-v3-core | `person_role` | An admin cleared the main role or removed a role of a person. |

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
| `redpanda.brokers` | (required) | `audit.brokers` | The Redpanda bootstrap servers. Each emitter gets the same value. |
| `audit.topicRetentionMs` | `604800000` (7 days) | `audit.retention_ms` | `retention.ms` of a new topic. `0` keeps the cluster default. |
| `audit.topicReplicationFactor` | `1` | `audit.replication_factor` | The replication factor of a new topic. Must be 1 or more. |

Until an audit store exists, the topic is the only copy of the events. Keep each event for 7 days or more. Events older than the retention are lost. The default replication factor is 1, because an install with one broker cannot make more copies. On a cluster with three brokers or more, set `audit.topicReplicationFactor` to 3.

A change to these values does not alter a topic that exists. To change the retention of an existing topic, run `rpk topic alter-config insight.audit.events --set retention.ms=<ms>`. To change the replication factor of an existing topic, recreate the topic.
