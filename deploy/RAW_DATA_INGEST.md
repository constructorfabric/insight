# Raw-data ingest

`POST /api/v3/v1/raw-data` stores one JSON record in the table of a declared
dataset. The caller sends a personal API token as `Authorization: Bearer <token>`.

## Enable

The chart deploys the service by default. An install with
`global.insightV3Core.deploy: false` does not serve the endpoint.

The service needs no ingest Secret. The gateway serves the endpoint on the
`/api/v3` route.

## Get a token

1. Sign in as a tenant admin.
2. Open the API tokens page of the portal.
3. Issue a token with the `v3:data-write` scope.
4. Copy the token. The page shows it one time only.

The token acts as its owner. It stops when the owner loses the admin role,
when it expires, or when the owner revokes it. A revoked token stops at its
next request.

## Ingest

An admin declares the dataset first with `PUT /api/v3/v1/datasets/{name}`.
Then a connector writes records:

```bash
curl --fail-with-body https://insight.example.com/api/v3/v1/raw-data \
  -H "Authorization: Bearer ${INSIGHT_API_TOKEN}" \
  -H 'Content-Type: application/json' \
  --data '{"dataset":"example_events","raw_data":{"id":1,"state":"open"}}'
```

The answer is `204` with no body. `raw_data` is stored whole and is not
interpreted.

The request body is limited to 1 MiB. Each pod admits 64 concurrent writes.
Responses use canonical problem JSON:

- 400 for an invalid body.
- 401 for a missing or unknown token.
- 403 when the owner is not an admin or the token has no `v3:data-write` scope.
- 404 for a dataset that nobody declared.
- 413 for an oversized body.
- 429 for write capacity.
- 504 for a database timeout.
- 500 for other backend failures.

## Access scope

A token with `v3:data-write` writes to every declared dataset of its tenant.
Give one token to each connector, so that you can revoke one connector alone.
Require HTTPS.
