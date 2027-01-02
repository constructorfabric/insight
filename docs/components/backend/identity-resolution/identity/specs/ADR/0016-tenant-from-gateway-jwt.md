# ADR-0016: Tenant Only From the Verified Gateway JWT

<!-- toc -->

- [Context and Problem Statement](#context-and-problem-statement)
- [Decision Drivers](#decision-drivers)
- [Considered Options](#considered-options)
- [Decision Outcome](#decision-outcome)
  - [Consequences](#consequences)
  - [Confirmation](#confirmation)
- [Pros and Cons of the Options](#pros-and-cons-of-the-options)
  - [Signed claim only (chosen)](#signed-claim-only-chosen)
  - [Composite chain of header, claim and config](#composite-chain-of-header-claim-and-config)
  - [Signed claim with a config fallback](#signed-claim-with-a-config-fallback)
- [More Information](#more-information)
- [Traceability](#traceability)

<!-- /toc -->

**ID**: `cpt-insightspec-adr-0016-tenant-from-gateway-jwt`

**Status:** Accepted. Supersedes ADR-0005.

## Context and Problem Statement

Every query of the service has a tenant predicate on
`insight_tenant_id`. ADR-0005 resolved the tenant with a chain of three
sources: the header `X-Insight-Tenant-Id`, a JWT claim stub, and the
config field `tenant_default_id`. The service does not implement this
chain.

The authenticator mints one signed `tenant_id` claim in each gateway
JWT (authenticator DESIGN, DD-AUTH-04). The gateway strips client
credentials and sends this JWT downstream. A header is not signed. A
client can write any value into it.

## Decision Drivers

- The tenant is a trust decision. Only a signed value can name it.
- One tenant source per request. Two sources give an order rule, and
  an order rule gives a bypass.
- A request without a tenant fails. The service never picks a tenant
  for the caller.

## Considered Options

- Signed claim only.
- Composite chain of header, claim and config (ADR-0005).
- Signed claim with a config fallback.

## Decision Outcome

The service reads the tenant of a request only from the verified
gateway JWT. The verified JWT gives `SecurityContext::subject_tenant_id()`.
The service reads no request header for the tenant. The service uses no
config value as the tenant of a request.

A request with a nil tenant fails with `400` (`failed_precondition`,
violation type `tenant_unresolved`). `src/api/gate.rs::require_caller`
applies this check to the user endpoints. The internal endpoints that
read tenant data apply the same check.

The config field `tenant_default_id` is not a request fallback. Only
the persons-seed runner (`src/seed_runner.rs`) reads it. The runner
writes seed rows under this tenant.

`POST /internal/persons/provision` takes its tenant from the token.
The service principal sends a `tenant_id` in the request body. The
service refuses the request when this value is not the tenant of the
token, or when the token has no tenant (#4466).

### Consequences

- An unsigned header cannot change the tenant of a request.
- A caller without a gateway JWT gets no data. A service caller uses a
  service token from the authenticator. The token carries one
  `tenant_id` claim.
- The chart sets `tenant_default_id` only from
  `authenticator.oidc.defaultTenantId`. The request path and the seed
  path then agree on the tenant.
- Sign-in provisions a person in the tenant of the token. An account
  bound in one tenant does not block its sign-in in another tenant.
- A second tenant on one install still needs a change to the seed
  runner. It must take its tenant from the run, not from the config.
  The `seed-admins` subcommand takes the tenant of each admin from its
  input file (#4384).

### Confirmation

- `src/api/gate.rs::require_caller` refuses a nil tenant on the
  SecurityContext with `tenant_unresolved`.
- `src/api/http_live_tests.rs`: a caller of tenant A does not see
  persons of tenant B.
- `src/infra/db/login_provision_live_tests.rs`: sign-in provisions in
  the tenant of the token. A token of tenant A does not provision in
  tenant B.
- A search of `src/` finds no reader of a tenant request header.

## Pros and Cons of the Options

### Signed claim only (chosen)

- Good, because the tenant has one source, and that source is signed.
- Good, because each handler reads the tenant in the same way.
- Bad, because a local caller without a JWT must get a token from the
  authenticator first.

### Composite chain of header, claim and config

- Good, because an internal caller can send the tenant without a token.
- Bad, because any client that reaches the service can name any tenant.
- Bad, because the order of the chain decides the trust, and the
  order is easy to change by mistake.

### Signed claim with a config fallback

- Good, because a single-tenant install works without the claim.
- Bad, because a JWT without a tenant silently reads the default
  tenant. On a multi-tenant install this is a data leak.

## More Information

- Authenticator DESIGN, DD-AUTH-04: one signed `tenant_id` per JWT; an
  unsigned tenant header is not a trust source.
- Issue constructorfabric/insight#4427.

## Traceability

- [`cpt-insightspec-fr-identity-lookup-400-tenant`](../PRD.md#missing-tenant-returns-rfc-7807)
- [`cpt-insightspec-principle-identity-tenant-from-jwt`](../DESIGN.md#tenant-only-from-the-verified-jwt)
- [`cpt-insightspec-seq-identity-tenant-unresolved`](../DESIGN.md#tenant-unresolved)
