# SQL query API

`POST /api/sql/query` executes SQL without saving a query. It uses the same
read-only ClickHouse account, grants, SQL validation, and per-pod concurrency
budget as MCP. MCP OAuth is unchanged.

## Enable

Create the operator-managed Secret `insight-mcp-creds` in the release
namespace, with the key `clickhouse-password`. It holds the ClickHouse password
of the SQL explorer. Reuse this Secret if MCP is already configured.

Enable the endpoint in Helm values:

```yaml
global:
  sqlApi:
    enabled: true
```

Enable the SQL API only in an installation with one tenant. When `tenants`
has more than one entry, the chart refuses `global.sqlApi.enabled`, and
`global.mcp.enabled` together with `global.mcp.querySql`. Raw SQL cannot be
bound to one tenant.

MCP does not need to be enabled. The existing `analytics.mcp` values configure
the shared listener, ClickHouse credentials, and concurrency budget. When either
feature is enabled, database provisioning creates the read-only explorer access.
Leave `global.mcp.enabled` and `global.mcp.publicUrl` unchanged.

Inherit gateway route defaults. A custom `gateway.gateway.routes` list replaces
the complete default list and must explicitly include `/api/sql/query` with
`auth: api_token`, upstream `http://{{ .Release.Name }}-analytics:8086`,
`timeoutMs: 40000`, and `sqlApiOnly: true`. It must also keep `/api/authenticator`
with `stripPrefix: true`.

For Docker Compose, set `SQL_API_ENABLED=true` and `CLICKHOUSE_MCP_PASSWORD`
in your untracked environment file.

## Personal tokens

The SQL API accepts only a personal token. A tenant admin issues it. Send it as
`Authorization: Bearer <token>`. On the v3 surfaces, the token acts as its
owner, with the rights of the owner. An MCP client uses it in place of the
OAuth sign-in.

A token opens only the surfaces of its scopes:

| Scope | Surface |
|-------|---------|
| `sql:read` | `POST /api/sql/query` |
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
owner loses the admin role. A revoke deletes the token at once. The gateway can keep
the last grant of the token for 5 seconds, so a request with it gets 401 within 5 seconds. An expired token stays in the list until its owner revokes it.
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

A personal token with `sql:read` gives access to all SQL explorer data of the
installation. There are no automatic tenant-row filters on this endpoint, so
the chart allows it only in an installation with one tenant.
Give a token only to operators authorized to access the entire allowed dataset.
To close the endpoint for every token, disable `global.sqlApi.enabled`.
