# SQL query API

`POST /api/sql/query` executes SQL without saving a query. It uses the same
read-only ClickHouse account, grants, SQL validation, and per-pod concurrency
budget as MCP. MCP OAuth is unchanged.

## Enable

Create two operator-managed Kubernetes Secrets in the release namespace:

- `insight-mcp-creds`, key `clickhouse-password`: the existing SQL explorer
  ClickHouse password. Reuse this Secret if MCP is already configured.
- `insight-sql-api-creds`, key `token`: a separate, cryptographically random
  instance token. Generate at least 32 random bytes, for example with
  `openssl rand -hex 32`, and store it in your secret manager. Never commit
  plaintext credentials; SealedSecrets can carry them in GitOps.

Token strength is the operator's responsibility. Startup checks length and
character validity, not randomness; never use a memorable phrase or repeated
characters as the token. Rate limiting is not a substitute for a random secret.

Enable the endpoint in Helm values:

```yaml
global:
  sqlApi:
    enabled: true
analytics:
  sqlApi:
    tokenSecret: insight-sql-api-creds
    tokenKey: token
```

MCP does not need to be enabled. The existing `analytics.mcp` values configure
the shared listener, ClickHouse credentials, and concurrency budget. When either
feature is enabled, database provisioning creates the read-only explorer access.
Leave `global.mcp.enabled` and `global.mcp.publicUrl` unchanged.

Inherit gateway route defaults. A custom `gateway.gateway.routes` list replaces
the complete default list and must explicitly include `/api/sql/query` with
`auth: api_token`, upstream `http://{{ .Release.Name }}-analytics:8086`,
`timeoutMs: 40000`, and `sqlApiOnly: true`. It must also keep `/api/authenticator`
with `stripPrefix: true`.

For Docker Compose, set `SQL_API_ENABLED=true`, `SQL_API_TOKEN`, and
`CLICKHOUSE_MCP_PASSWORD` in your untracked environment file. Restart analytics
after changing the token. In Kubernetes, update the token Secret and roll the
analytics Deployment: environment-injected secrets are read only at startup.
During a rolling rotation, old and new pods may temporarily accept different tokens.

## Personal tokens

A tenant admin can use a personal token in place of the instance token. The
instance token continues to work. Send a personal token as
`Authorization: Bearer <token>`. On the v3 surfaces, the token acts as its
owner, with the rights of the owner. An MCP client uses it in place of the
OAuth sign-in.

A token opens only the surfaces of its scopes:

| Scope | Surface |
|-------|---------|
| `sql:read` | `POST /api/sql/query`, with the same SQL access as the instance token |
| `v3:api` | `/api/v3`, except the data writes |
| `v3:mcp` | the MCP server at `/mcp/v3` |
| `v3:data-write` | `POST /api/v3/v1/raw-data`, `PUT` and `DELETE /api/v3/v1/datasets/{name}`, and the `put_dataset` MCP tool together with `v3:mcp` |

A token without the scope of a surface gets `403` with `reason`
`insufficient_scope` and the missing `scope` in `context`. The gateway does not
cache this answer. The authenticator puts the scopes in the gateway JWT, and
insight-v3-core checks `v3:data-write` again on each data write.

A token made before scopes holds `sql:read` only.

An admin opens **API tokens** in the account menu and creates a token with a
name, a lifetime of 1 to 365 days and one or more scopes. The scopes do not
change later. To change them, create a new token. The dialog shows the token
one time only.
Each admin sees and revokes only their own tokens. The list shows a hint for
each token, for example `iapi_v1_0190ab******k3Fq`: the start and the end of the
token.

The authenticator stores the tokens in MariaDB. Set its `database_url`. The
authenticator does not start without it. MariaDB keeps a PBKDF2 hash of each
token, never the token.
`docs/components/backend/authenticator/openapi.json` has the contract of
`/api/authenticator/v1/api-tokens`. The list uses the gears page contract:
`limit` or `$top`, `cursor` or `$skiptoken`, and `page_info` in the answer.
The default and the maximum page size is the gears `max_top`, 1000.

A token stops working when it expires, when its owner revokes it, or when its
owner loses the admin role. A revoke deletes the token at once. The audit event
keeps the reason. An expired token stays in the list until its owner revokes it.
Two tokens of one admin can have the same name.

## Query

With `INSIGHT_SQL_TOKEN` supplied by your secret manager:

```bash
curl --fail-with-body https://insight.example.com/api/sql/query \
  -H "Authorization: Bearer ${INSIGHT_SQL_TOKEN}" \
  -H 'Content-Type: application/json' \
  --data '{"sql":"SELECT 1 AS answer"}'
```

```json
{
  "columns": [{"name": "answer", "type": "UInt8"}],
  "rows": [{"answer": 1}],
  "row_count": 1,
  "truncated": false
}
```

Discover available relations through `system.databases`, `system.tables`, and
`system.columns`. The same grants cover bronze, staging, silver, the configured
gold database, identity, and config. No new grants are introduced by this API.

Only one SELECT/WITH statement is accepted. Multiple CTEs, subqueries, joins,
and unions are allowed. Query SETTINGS/FORMAT and external table functions are
rejected. SQL is capped at 64 KiB and the request body at 128 KiB. The shared
executor caps ClickHouse response bytes at 5 MiB. Shared API and MCP database
limits allow scanning 10 million rows / 1 GiB and returning 5,000 rows / 5 MiB,
with 512 MiB query memory, two threads, and a 30-second execution timeout.
The scan limits apply when database provisioning runs, including on upgrades.
Exceeding a limit fails the query;
results are not silently truncated.

Responses use canonical problem JSON for errors: 400 for invalid requests/SQL,
401 for missing or invalid tokens, 413 for oversized bodies or SQL, 429 for
query capacity, result-size, or database resource limits, 504 for query timeouts,
and 500 for other backend failures. Recognized database exceptions are classified
using [ClickHouse's numeric error codes](https://github.com/ClickHouse/ClickHouse/blob/master/src/Common/ErrorCodes.cpp);
unrecognized exceptions remain generic backend failures. Responses are marked `Cache-Control:
no-store`. Database details and the token are not returned in errors.

## Access scope

The instance token and a personal token give access to all SQL explorer data of
the installation. There are no automatic tenant-row filters on this endpoint.
Give a token only to operators authorized to access the entire allowed dataset.
To revoke the instance token, rotate it or disable
`global.sqlApi.enabled`.
