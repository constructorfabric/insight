---
status: proposed
date: 2026-07-06
---

> [!WARNING]
> **Under review — audited against the implementation and found inaccurate in places.**
> Read it against the code, not as authority. The specific claims the code contradicts
> are listed in [docs/components/backend/README.md](../README.md#backend-specs--under-review). Where this
> document and the committed `openapi.json` disagree, the contract is right.

# DESIGN -- Authenticator Service

- [ ] `p3` - **ID**: `cpt-insightspec-design-auth`

<!-- toc -->

- [1. Architecture Overview](#1-architecture-overview)
  - [1.1 Architectural Vision](#11-architectural-vision)
  - [1.2 Architecture Drivers](#12-architecture-drivers)
  - [1.3 Architecture Layers](#13-architecture-layers)
- [2. Principles & Constraints](#2-principles--constraints)
  - [2.1 Design Principles](#21-design-principles)
  - [2.2 Constraints](#22-constraints)
- [3. Technical Architecture](#3-technical-architecture)
  - [3.1 Domain Model](#31-domain-model)
  - [3.2 Component Model](#32-component-model)
  - [3.3 API Contracts](#33-api-contracts)
  - [3.4 Internal Dependencies](#34-internal-dependencies)
  - [3.5 External Dependencies](#35-external-dependencies)
  - [3.6 Interactions & Sequences](#36-interactions--sequences)
  - [3.7 Database schemas & tables](#37-database-schemas--tables)
  - [3.8 Gateway JWT Claim Contract](#38-gateway-jwt-claim-contract)
  - [3.9 Configuration Surface](#39-configuration-surface)
  - [3.10 Gear Anatomy](#310-gear-anatomy)
- [4. Cross-Cutting Concerns](#4-cross-cutting-concerns)
  - [4.1 Cookie Hardening](#41-cookie-hardening)
  - [4.2 CSRF Defense](#42-csrf-defense)
  - [4.3 Janitor and Leader Election](#43-janitor-and-leader-election)
  - [4.4 Rate Limiting](#44-rate-limiting)
  - [4.5 Key Rotation](#45-key-rotation)
  - [4.6 Bootstrap Guardrails](#46-bootstrap-guardrails)
  - [4.7 Observability](#47-observability)
- [5. Design Decisions](#5-design-decisions)
  - [Inherited decisions](#inherited-decisions)
  - [Superseded decisions](#superseded-decisions)
  - [DD-AUTH-01: JWT Minted at Login, Linked 1:1 to the Session](#dd-auth-01-jwt-minted-at-login-linked-11-to-the-session)
  - [DD-AUTH-02: Session Identity / Credential Split](#dd-auth-02-session-identity--credential-split)
  - [DD-AUTH-03: Background IdP Token Refresh](#dd-auth-03-background-idp-token-refresh)
  - [DD-AUTH-04: Tenants and Roles in the JWT](#dd-auth-04-tenants-and-roles-in-the-jwt)
  - [DD-AUTH-05: Service Tokens via RFC 7523 Assertions and a Public-Key Registry](#dd-auth-05-service-tokens-via-rfc-7523-assertions-and-a-public-key-registry)
  - [DD-AUTH-06: Two Listeners for Two Internal Surfaces](#dd-auth-06-two-listeners-for-two-internal-surfaces)
  - [DD-AUTH-07: Access-Control Claims Fetched Once, at Login](#dd-auth-07-access-control-claims-fetched-once-at-login)
  - [DD-AUTH-08: Empty-Table First-Admin Bootstrap plus INSTALLER](#dd-auth-08-empty-table-first-admin-bootstrap-plus-installer)
  - [DD-AUTH-09: View-As Override at Session Mint, Gated by an Environment Flag](#dd-auth-09-view-as-override-at-session-mint-gated-by-an-environment-flag)
  - [DD-AUTH-10: Single-Slot Session Keyspace (`{asm}:` Hash Tag)](#dd-auth-10-single-slot-session-keyspace-asm-hash-tag)
  - [RESOLVED (step 07): ES256 for the Gateway JWT](#resolved-step-07-es256-for-the-gateway-jwt)
- [6. Traceability](#6-traceability)

<!-- /toc -->

---

## 1. Architecture Overview

### 1.1 Architectural Vision

The authenticator is a standalone BFF service: no proxying, plus the two routing-adjacent things that are auth (not proxy) work — the cookie-to-JWT exchange and JWKS publication. nginx (see [Gateway DESIGN](../gateway/DESIGN.md)) does the routing; the authenticator answers its `auth_request` subrequests.

Three deliberate changes against the old BFF spec shape the design. First, the gateway JWT is **born at login together with the session** and stored linked 1:1 to it -- not minted lazily per request; the hot path serves a stored token and reissues it ahead of expiry. Second, the session's **identity is split from its credential**: a stable `session_id` (UUIDv7) keys everything server-side, while the cookie value is a rotating mapping to it -- rotation is one write plus one expiring key. Third, **IdP tokens are refreshed in the background**, so a session can never outlive the IdP's willingness to vouch for the user.

The authenticator is a plain HTTP service: no proxying, no K8s API access, no streaming -- deliberately small and testable, because it is the security-critical core. It is an idiomatic gears-rust toolkit gear (see 3.10), stateless across pods, with session state in Redis and background workers behind a Redis leader lock. Personal API tokens are stored in MariaDB. The gateway caches each token exchange, so MariaDB is not read on every request. The `auth_request` pattern (Envoy `ext_authz` is the same contract) keeps it edge-agnostic: if nginx is ever replaced, the authenticator survives untouched.

### 1.2 Architecture Drivers

#### Functional Drivers

| Requirement | Design Response |
|---|---|
| `cpt-insightspec-fr-auth-oidc-login` | Confidential OIDC client with PKCE; IdP tokens stored in the session record only; session-fixation revoke on callback |
| `cpt-insightspec-fr-auth-session-model` | Stable `session_id` (UUIDv7) keys everything; `{asm}:token:<token>` mapping is the only rotating artifact |
| `cpt-insightspec-fr-auth-session-cookie` | `__Host-`-prefixed opaque cookie, TTL 600 s default, set on `/auth/callback` |
| `cpt-insightspec-fr-auth-session-refresh` | New mapping write + old-mapping grace TTL; `refresh_at` with 90 s margin and 120 s jitter window |
| `cpt-insightspec-fr-auth-session-store` | Redis keyspace in 3.7: session HASH, token mapping, linked JWT, ZSET index, sid index, refresh-due ZSET; MULTI/EXEC pipelines |
| `cpt-insightspec-fr-auth-linked-jwt` | JWT Issuer mints at login; exchange serves stored JWT; reissue-ahead with `SET NX EX` (stampede-safe) |
| `cpt-insightspec-fr-auth-authz-exchange` | `GET /internal/authz`: two Redis reads on the hot path; `Cache-Control` computed per response |
| `cpt-insightspec-fr-auth-jwks` | Key Store over a mounted secret; static JWKS handler |
| `cpt-insightspec-fr-auth-session-list`, `cpt-insightspec-fr-auth-session-revoke` | ZSET index reads; one revoke pipeline shared by logout, back-channel, admin, and `invalid_grant` paths |
| `cpt-insightspec-fr-auth-logout` | Local + RP-initiated + back-channel receiver with `jti` replay guard |
| `cpt-insightspec-fr-auth-csrf` | Double-submit token bound to the session + `Origin` allowlist |
| `cpt-insightspec-fr-auth-idp-refresh` | Leader-elected refresher over `{asm}:idp_refresh_due`; per-session rotation lock; fail-open transport / fail-closed verdict |
| `cpt-insightspec-fr-auth-service-tokens` | Token listener + RFC 7523 verification against the registry; same signer, same JWKS |
| `cpt-insightspec-fr-auth-bootstrap` | Empty-table guard in the login path; INSTALLER as the production path |
| `cpt-insightspec-fr-auth-internal-reachability` | Two listeners (3.10); NetworkPolicies; credential checks on every endpoint |
| `cpt-insightspec-fr-auth-override` | View-as swap at session mint, gated by default-off `override_enabled` (DD-AUTH-09); `impersonator_*` fields in the session record; real principal audited |

#### NFR Allocation

| NFR ID | NFR Summary | Allocated To | Design Response | Verification Approach |
|--------|-------------|--------------|-----------------|----------------------|
| `cpt-insightspec-nfr-auth-exchange-p95` | Exchange within 5 ms p95 | Token Exchange | Two pipelined Redis reads; no IdP, no DB on the hot path | Load test, p95 at `/internal/authz` |
| `cpt-insightspec-nfr-auth-session-ttl` | TTL knobs via Helm | Config struct | All values in 3.9 deserialize from the gear config section | Integration test with overridden values |
| `cpt-insightspec-nfr-auth-cookie-attrs` | Hardened cookie attributes | Auth Controller | Single cookie helper; attributes hard-coded | Snapshot test on `Set-Cookie` |
| `cpt-insightspec-nfr-auth-audit` | 100% auth-event audit | Audit Emitter | One emitter called from every state change | Integration test per auth action |
| `cpt-insightspec-nfr-auth-rate-limit` | Layer-2 precise limits | Auth Controller | Redis token bucket by session/user + login-state cap | Flood test: 429 at cap, bounded Redis entries |
| `cpt-insightspec-nfr-auth-fail-closed` | No auth without Redis | Session Manager | No local cache; readiness = Redis + keys loaded. MariaDB is not in readiness: with it down the service stays ready and only personal-token calls fail | Kill Redis; verify 401/503 + not-ready. Kill MariaDB; verify the service stays ready and sessions still work |

**ADRs**:

- [`cpt-insightspec-adr-auth-0001-per-environment-idp-selection`](specs/ADR/0001-per-environment-idp-selection.md)
  (superseded) -- fakeidp for all dev environments; Dex, heavy brokers, and a dev-login endpoint
  rejected; the production IdP/broker deferred.
- [`cpt-insightspec-adr-auth-0002-real-idp-on-deployed-stands`](specs/ADR/0002-real-idp-on-deployed-stands.md)
  -- one shared, pre-provisioned Keycloak backs every deployed stand (realm per environment,
  roster-generated, `tenant_id` protocol mapper); supersedes ADR-0001 for CI and local k8s.
- [`cpt-insightspec-adr-auth-0003-keycloak-identity-broker`](specs/ADR/0003-keycloak-identity-broker.md)
  -- Keycloak adopted as the identity broker for customer IdPs and social logins (GitHub #2163),
  presenting one uniform OIDC issuer to the authenticator; realm content managed as code
  (keycloak-config-cli from gitops, secrets via sealed secrets); per-provider mappers inject the
  single `tenant_id` claim (DD-AUTH-04); amends ADR-0002 by retiring fakeidp everywhere
  (retirement completed 2026-08-07, #2198 -- Keycloak is the issuer in every dev/CI/e2e
  environment; deployed environments use the broker).

All three realise `cpt-insightspec-fr-auth-oidc-login` wiring without a code change -- the IdP
stays a config value. Remaining decisions are captured inline in
[section 5](#5-design-decisions) until extracted alongside implementation.

### 1.3 Architecture Layers

```mermaid
graph TB
    subgraph Browser
        SPA[React SPA]
    end

    subgraph Edge
        ING[Ingress - TLS]
        GW[nginx gateway<br/>auth_request + exchange cache]
    end

    subgraph AUTH["authenticator (gear)"]
        CTL["Auth Controller /auth/*"]
        EXC["Token Exchange /internal/authz"]
        TOK["Service Token Issuer /internal/token<br/>(second listener)"]
        JWT["JWT Issuer + Key Store + JWKS"]
        SM["Session Manager"]
        REF["IdP Refresher (leader)"]
        JAN["Janitor (leader)"]
    end

    subgraph State
        RD[(Redis - {asm}:* keys)]
        SEC[Mounted Secret<br/>signing keys]
        REG[Service registry<br/>gitops config]
    end

    subgraph External
        OIDC[Customer OIDC Provider]
        ID[Identity Service]
        AU[Audit Service]
    end

    SPA --> ING --> GW
    GW -->|/auth/* plain proxy| CTL
    GW -->|subrequest| EXC
    DS[Downstream services] -->|RFC 7523 assertion| TOK
    CTL --> SM
    EXC --> SM
    EXC --> JWT
    TOK --> JWT
    TOK --> REG
    JWT --> SEC
    SM --> RD
    REF --> RD
    REF --> OIDC
    JAN --> RD
    CTL <--> OIDC
    OIDC -.back-channel logout.-> CTL
    CTL --> ID
    CTL --> AU
```

| Layer | Responsibility | Technology |
|-------|---------------|------------|
| Edge | TLS, HSTS, routing, exchange cache | ingress + nginx gateway (separate artifact) |
| Auth API | OIDC handshake, session lifecycle, CSRF, `/auth/*` | toolkit gear, operation-builder routes |
| Exchange | Cookie-to-JWT subrequest target, JWKS | same gear, main listener |
| Service tokens | RFC 7523 verification, registry | same gear, second listener |
| Workers | IdP refresher, janitor | `stateful` capability, Redis leader lock |
| State | Sessions, mappings, JWTs, indexes, schedule | Redis |

- [ ] `p3` - **ID**: `cpt-insightspec-tech-auth`

## 2. Principles & Constraints

### 2.1 Design Principles

#### Opaque to the browser

- [ ] `p2` - **ID**: `cpt-insightspec-principle-auth-opaque-cookie`

The browser only ever sees an opaque session token. No JWTs, no IdP tokens, no claims. The JWT never reaches the browser -- it exists only between the gateway and downstream services.

#### One stable identity, one rotating credential

- [ ] `p2` - **ID**: `cpt-insightspec-principle-auth-identity-credential-split`

The `session_id` is the identity: born at login, dead at logout, the key for every server-side structure and the JWT `sid` claim. The cookie value is a credential: a TTL-bounded mapping that rotates freely without touching anything else. Audit and tracing correlate on one id from login to logout.

#### Eager JWT, reissue ahead of expiry

- [ ] `p2` - **ID**: `cpt-insightspec-principle-auth-eager-jwt`

The linked JWT is created with the session and refreshed before it grows stale, guaranteeing every served JWT at least the travel margin (default 60 s) of remaining validity. The hot path never signs; it reads.

#### Network position is never authentication

- [ ] `p2` - **ID**: `cpt-insightspec-principle-auth-zero-trust`

Every endpoint authenticates its caller with a credential (cookie, assertion, or gateway JWT) regardless of where the call came from. NetworkPolicies are defense-in-depth, not the mechanism. The authenticator's own admin surface verifies gateway JWTs exactly like any downstream service.

#### Fail closed on auth

- [ ] `p2` - **ID**: `cpt-insightspec-principle-auth-fail-closed`

Redis unreachable, malformed cookie, session past cap, definitive IdP refusal: 401 (or 503) and clear the cookie. Never serve a request with a guess. Transient IdP transport failures are the one deliberate fail-open (sessions survive an IdP blip).

#### One verification path for user and service traffic

- [ ] `p2` - **ID**: `cpt-insightspec-principle-auth-one-verification-path`

Service tokens are normal gateway JWTs signed with the same key and published in the same JWKS. A downstream service implements exactly one check.

### 2.2 Constraints

#### First-party cookie domain

- [ ] `p2` - **ID**: `cpt-insightspec-constraint-auth-same-host`

The SPA and the gateway share one hostname. `__Host-` forbids `Domain=` and pins the cookie to that host; consequently the SPA is routed through the gateway.

#### OIDC provider feature set

- [ ] `p2` - **ID**: `cpt-insightspec-constraint-auth-oidc-features`

Customer IdP must support authorization code with PKCE and RP-initiated logout, and is expected to issue refresh tokens to this client (`offline_access` where required). Back-channel logout is recommended, not required -- the refresher is the guaranteed deactivation path.

#### Toolkit gear, dash-free name

- [ ] `p2` - **ID**: `cpt-insightspec-constraint-auth-toolkit-gear`

The authenticator is an idiomatic gears-rust gear built on the published `cf-gears-*` crates (no git dependencies), living in the insight workspace like the analytics service. The gear name is dash-free (`authenticator`) so `APP__gears__authenticator__config__*` env overrides work in compose.

## 3. Technical Architecture

### 3.1 Domain Model

| Entity | Purpose | Storage |
|---|---|---|
| `Session` | Active login of one user on one device; stable identity (`session_id`, UUIDv7); holds person, tenants, roles snapshot, IdP linkage, IdP refresh token, expiries, CSRF token | Redis HASH `{asm}:session:<session_id>` |
| `SessionToken` | Rotating cookie credential; maps token to `session_id` | Redis STRING `{asm}:token:<token>` |
| `LinkedJwt` | The signed gateway JWT linked 1:1 to the session | Redis STRING `{asm}:jwt:<session_id>` |
| `UserSessionIndex` | All `session_id`s for one person, scored by expiry | Redis ZSET `{asm}:user_sessions:<tenant_id>:<person_id>` |
| `SidIndex` | Map (OIDC issuer, OIDC sid) to local sessions | Redis SET `{asm}:sid_index:<iss>:<idp_sid>` |
| `LoginState` | Per-login transient state (PKCE verifier, nonce) | Redis HASH `{asm}:login_state:<state>`, TTL 5 min |
| `IdpRefreshSchedule` | Sessions due for IdP token refresh, scored by due time | Redis ZSET `{asm}:idp_refresh_due` |
| `ServiceRegistryEntry` | Service name, public key(s) (inline or by file path), allowed roles | Gitops-reviewable config (mounted) |
| `SigningKey` | Current + previous JWT signing keys | Mounted K8s Secret, in-process cache |
| `PersonalApiToken` | Long-lived API token of one person: tenant, person, label, hint, scopes, creator, creation and expiry time, and a PBKDF2-HMAC-SHA256 hash of the token with the key id as the salt; the token itself is never stored. A revoke deletes the row; an expired row stays until its owner revokes it | MariaDB table `api_tokens` in schema `authenticator` |

Relationships:
- `Person` (owned by Identity Service) has 0..N `Session`s.
- `Session` has exactly one live `LinkedJwt` and 1..2 live `SessionToken` mappings (two only during the rotation grace).
- `Session` has 0..1 `SidIndex` membership (only if the IdP supplies `sid`) and exactly one `IdpRefreshSchedule` entry while refresh is enabled.

### 3.2 Component Model

```mermaid
graph LR
    subgraph Authenticator
        CTL[Auth Controller]
        EXC[Token Exchange]
        STI[Service Token Issuer]
        SM[Session Manager]
        OIDCC[OIDC Client]
        JWTI[JWT Issuer]
        KS[Key Store]
        CSRF[CSRF Verifier]
        REF[IdP Refresher]
        JAN[Janitor]
        AUD[Audit Emitter]
    end

    subgraph Ext
        RD[(Redis)]
        IDP[OIDC Provider]
        IDS[Identity Service]
        RP[Redpanda]
        REG[Service registry config]
    end

    CTL --> OIDCC
    CTL --> SM
    CTL --> CSRF
    CTL --> AUD
    CTL --> IDS
    CTL --> JWTI
    EXC --> SM
    EXC --> JWTI
    STI --> JWTI
    STI --> REG
    JWTI --> KS
    SM --> RD
    OIDCC --> IDP
    REF --> RD
    REF --> IDP
    JAN --> RD
    AUD --> RP
```

#### Auth Controller

- [ ] `p2` - **ID**: `cpt-insightspec-component-auth-controller`

##### Why this component exists
The single owner of every endpoint under `/auth/*` -- the only place where session state changes start.

##### Responsibility scope
Login start, OIDC callback (including the session-fixation revoke, person resolution, claim snapshot, session + linked-JWT creation in one pipeline, and the empty-table bootstrap check), refresh, logout, session list/revoke (self and gateway-JWT-authenticated admin), back-channel logout receiver, CSRF token issuance, `/auth/me`.

##### Responsibility boundaries
Does not authorize business operations. Does not own person data (Identity Service does). Does not serve the exchange or mint service tokens.

##### Related components (by ID)
- `cpt-insightspec-component-auth-session-manager` -- creates / reads / refreshes / revokes sessions.
- `cpt-insightspec-component-auth-oidc-client` -- runs the OIDC handshake.
- `cpt-insightspec-component-auth-jwt-issuer` -- mints the linked JWT at login.
- `cpt-insightspec-component-auth-csrf-verifier` -- issues and checks CSRF tokens.
- `cpt-insightspec-component-auth-audit-emitter` -- publishes auth events.

#### Session Manager

- [ ] `p2` - **ID**: `cpt-insightspec-component-auth-session-manager`

##### Why this component exists
The single entry point for every read or write of session state; centralizes the atomicity guarantees.

##### Responsibility scope
Create, resolve-by-token, refresh-rotate, list-by-user, revoke (single / all-but-current / all / by-user). Keeps the session record, token mapping, linked JWT, both indexes, and the refresh schedule consistent with MULTI/EXEC pipelines:

- **Create** -- one pipeline: session HASH + `EXPIREAT`, token mapping, linked JWT, ZSET add, sid-index add, refresh-due add (jittered score).
- **Refresh** -- one pipeline: new token mapping, old mapping TTL shortened to `refresh_grace_ms`, session `expires_at` + TTL update, ZSET score update. No RENAME, no swap keys, no index churn -- the stable `session_id` never moves.
- **Revoke** -- one pipeline per session: delete session, linked JWT, live token mapping(s), ZSET member, sid-index member, refresh-due member. Idempotent. Shared verbatim by logout, back-channel, admin revoke, and the refresher's `invalid_grant` path.

##### Responsibility boundaries
Does not call the OIDC provider. Does not authenticate requests by itself. Does not own the cookie format.

##### Related components (by ID)
- `cpt-insightspec-component-auth-controller` -- primary writer.
- `cpt-insightspec-component-auth-exchange` -- hot-path reader.
- `cpt-insightspec-component-auth-idp-refresher` -- schedule consumer, revoke caller.

#### Token Exchange

- [ ] `p2` - **ID**: `cpt-insightspec-component-auth-exchange`

##### Why this component exists
The gateway's `auth_request` target -- the session check and JWT injection behind one subrequest.

##### Responsibility scope
`GET /internal/authz`: resolve `{asm}:token:<token>` to `session_id`, load session, refuse it with `401` when the `X-Gateway-Host` of the gateway does not belong to the tenant of the session (`session_denied_other_host`), read the linked JWT; under the reissue age, return it as-is; past it, rebuild claims from the session record, sign, `SET {asm}:jwt:{session_id} NX EX` (parallel requests converge on one canonical JWT), return the winner. Emit `X-Gateway-Jwt`, `X-Gateway-Tenant` (the `tenant_id` claim of that JWT, for the gateway access log only) and the `Cache-Control` header (`max-age = min(authz_cache_max_age, jwt_exp - now - 60 s)` on 200, `no-store` otherwise).

##### Responsibility boundaries
Never writes session state other than the JWT slot. Never sets cookies (the subrequest response's `Set-Cookie` would be discarded by nginx anyway). No correlation-id generation -- the response is cacheable; correlation ids are minted at the edge.

##### Related components (by ID)
- `cpt-insightspec-component-auth-session-manager` -- session reads.
- `cpt-insightspec-component-auth-jwt-issuer` -- reissue path.

#### JWT Issuer and Key Store

- [ ] `p2` - **ID**: `cpt-insightspec-component-auth-jwt-issuer`

##### Why this component exists
Single signer for user and service tokens; single source for JWKS.

##### Responsibility scope
Build claims (3.8), sign with the current key, serve `GET /.well-known/jwks.json` (current + previous public keys, cacheable). Key material comes from a plain mounted secret; rotation is a file re-read or pod restart with a `current`+`previous` overlap window (at least jwt TTL + downstream JWKS cache age, about 65 minutes) -- no K8s API watch.

##### Responsibility boundaries
Does not verify inbound JWTs (the host's auth pipeline does, for the admin surface). Does not choose claims -- callers pass the session record or registry entry.

##### Related components (by ID)
- `cpt-insightspec-component-auth-exchange` -- reissue caller.
- `cpt-insightspec-component-auth-service-token-issuer` -- service-token caller.
- `cpt-insightspec-component-auth-controller` -- login-time mint caller.

#### Service Token Issuer

- [ ] `p2` - **ID**: `cpt-insightspec-component-auth-service-token-issuer`

##### Why this component exists
No-user workloads need signed identity without a secret in transit.

##### Responsibility scope
`POST /internal/token` on the second listener: validate the RFC 7523 assertion (signature against the registry's public keys, `aud`, `exp` at most 60 s), require a tenant scope (reject `400` if none), replay-guard `jti` (`SET NX`, same pattern as `{asm}:logout_jti`), audit, and mint a token with a stable per-service UUID `sub` (deterministic v5), `sub_type = service`, registry roles (including `service`), and the requested single `tenant_id`.

##### Responsibility boundaries
Does not manage the registry (gitops does). Does not issue user tokens.

##### Related components (by ID)
- `cpt-insightspec-component-auth-jwt-issuer` -- signer.
- `cpt-insightspec-component-auth-audit-emitter` -- issuance audit.

#### OIDC Client

- [ ] `p2` - **ID**: `cpt-insightspec-component-auth-oidc-client`

##### Why this component exists
Encapsulates the OIDC protocol: authorize, exchange, refresh, end-session, validate logout token.

##### Responsibility scope
Authorization code + PKCE flow, ID-token validation, RP-initiated logout URL construction, back-channel `logout_token` validation, and the refresh-token grant used by the IdP Refresher. Reuses the existing oidc-authn-plugin infrastructure where it fits (issuer discovery, JWKS cache with `kid` refresh, single-flight, circuit breaker); the code+PKCE client itself is new (that plugin only verifies tokens).

##### Responsibility boundaries
Does not store sessions; holds no IdP tokens beyond one operation.

##### Related components (by ID)
- `cpt-insightspec-component-auth-controller` -- login/logout caller.
- `cpt-insightspec-component-auth-idp-refresher` -- refresh-grant caller.

#### IdP Refresher

- [ ] `p2` - **ID**: `cpt-insightspec-component-auth-idp-refresher`

##### Why this component exists
The session must not outlive the IdP's willingness to vouch for the user, even when the IdP has no back-channel logout.

##### Responsibility scope
Leader-elected worker (Redis lock) owned by the gear's runnable capability. Loop: `ZRANGEBYSCORE {asm}:idp_refresh_due 0 now`, spawn one refresh task per due session under a per-session lock (refresh-token rotation is one-time-use; racing burns the grant), bounded by a semaphore (`idp.refresh_concurrency`, default 128 -- politeness toward the customer IdP, not our capacity). Store rotated tokens back and re-schedule with write-time jitter. `invalid_grant` verdict: revoke all linked sessions via the Session Manager's standard pipeline. Transient errors (timeout, 5xx, 429 with `Retry-After`): backoff and retry, never revoke.

##### Responsibility boundaries
Does not talk to the browser. Does not decide policy beyond the configured `no_refresh_token_policy`.

##### Related components (by ID)
- `cpt-insightspec-component-auth-session-manager` -- schedule source and revoke pipeline.
- `cpt-insightspec-component-auth-oidc-client` -- refresh grant.

#### CSRF Verifier

- [ ] `p2` - **ID**: `cpt-insightspec-component-auth-csrf-verifier`

##### Why this component exists
Defense-in-depth on top of `SameSite=Strict` for state-changing `/auth/*` methods.

##### Responsibility scope
Issue per-session CSRF tokens at login, constant-time compare on POST/PUT/PATCH/DELETE, fall back to `Origin` allowlist verification.

##### Responsibility boundaries
Does not protect `/api/*` (gateway strips nothing relevant there; `SameSite=Strict` plus JWT verification cover it). Does not store the token outside the session record.

##### Related components (by ID)
- `cpt-insightspec-component-auth-controller` -- consumer.

#### Janitor

- [ ] `p2` - **ID**: `cpt-insightspec-component-auth-janitor`

##### Why this component exists
Per-key Redis TTLs remove records, but the ZSET indexes and the refresh schedule still list dead members until trimmed.

##### Responsibility scope
Leader-elected periodic pass over single, well-known keys: `ZREMRANGEBYSCORE` expired members from `{asm}:login_state_live` and orphans from `{asm}:idp_refresh_due`; emit backlog/removed metrics. Per-user session indexes are trimmed inline by their writers and TTL-bounded, so the pass never scans the keyspace.

##### Responsibility boundaries
Does not delete session records (TTL does). One leader per pass.

##### Related components (by ID)
- `cpt-insightspec-component-auth-session-manager` -- shares key conventions; janitor trims only.

#### Audit Emitter

- [ ] `p2` - **ID**: `cpt-insightspec-component-auth-audit-emitter`

##### Why this component exists
Every auth-relevant action lands on the audit topic with the same envelope and correlation fields.

##### Responsibility scope
Publish login OK/fail, refresh, logout, revoke (single/all/admin), back-channel logout, `invalid_grant` kills, service-token issuance, bootstrap-admin creation.

##### Responsibility boundaries
Does not run audit policy or long-term retention -- the Audit Service does. **Interim note (no consumer yet):** the Audit Service (`cpt-insightspec-component-be-audit-service`, drain -> ClickHouse) is not yet built, so nothing consumes `insight.audit.events`. The topic is the only copy of the events, so the emitter creates it with a `retention.ms` of 7 days (`authenticator.audit.retention_ms`). Events older than that are lost. The structured `target: "audit"` logs, shipped to Loki, are a second trail. Revisit the retention once the consumer lands.

The emitter is the shared crate `insight-audit`. The envelope, the action names, the tenant rule and the producer behavior are in [Audit events](../audit/AUDIT-EVENTS.md). Publishing is non-blocking: a bounded queue drops an event when it is full and counts it in `insight_audit_dropped_total{service="authenticator"}`. Thus auth availability never depends on Redpanda. A sign-in refused for an unknown `Host` has no tenant, so it stays in the structured log only.

##### Related components (by ID)
- `cpt-insightspec-component-auth-controller`, `cpt-insightspec-component-auth-service-token-issuer`, `cpt-insightspec-component-auth-idp-refresher` -- callers.

### 3.3 API Contracts

- [ ] `p2` - **ID**: `cpt-insightspec-design-auth-api-spec`

Implements the API declared in [PRD section 7.1](./PRD.md#71-public-api-surface) (`cpt-insightspec-interface-auth-api`).

- **Contracts**: `cpt-insightspec-contract-auth-gateway-jwt`, `cpt-insightspec-contract-auth-authz-exchange`, `cpt-insightspec-contract-auth-jwks-url`, `cpt-insightspec-contract-auth-oidc`, `cpt-insightspec-contract-auth-service-registry`, `cpt-insightspec-contract-auth-sdk`
- **Technology**: REST / OpenAPI (generated by the toolkit's operation registry)
- **Location**: generated `/openapi.json` -- the machine-checkable form of the gateway subrequest contract; the gateway's configurator and e2e tests check against it

| Method | Path | Listener | Auth | Stability |
|---|---|---|---|---|
| GET | `/auth/login` | main | none | stable |
| GET | `/auth/callback` | main | none (state/nonce/PKCE) | stable |
| POST | `/auth/refresh` | main | session cookie | stable |
| POST | `/auth/logout` | main | session cookie + CSRF | stable |
| GET | `/auth/me` | main | session cookie | stable |
| GET | `/auth/sessions` | main | session cookie | stable |
| DELETE | `/auth/sessions/{id}` | main | session cookie + CSRF | stable |
| DELETE | `/auth/sessions` | main | session cookie + CSRF; admin/service variant: gateway JWT with authorized role | stable |
| POST | `/auth/oidc/back-channel-logout` | main | OIDC `logout_token` | stable |
| GET | `/auth/csrf` | main | session cookie | stable |
| GET | `/internal/authz` | main | session cookie (the exchange) | stable |
| GET | `/.well-known/jwks.json` | main | none (public keys) | stable |
| POST | `/internal/token` | token | RFC 7523 assertion | stable |

Exchange response contract (the load-bearing part): `200` + `X-Gateway-Jwt: Bearer <jwt>` + `X-Gateway-Tenant: <tenant_id claim>` + `Cache-Control: max-age = min(authz_cache_max_age, jwt_exp - now - 60 s)`; `401` (no/expired session, or a session of another tenant than the tenant of `X-Gateway-Host`) + `Cache-Control: no-store`; any other status is treated by the gateway as "authenticator unavailable" and fails closed.

Personal API token scopes: a token holds one or more of `sql:read`, `v3:api`, `v3:mcp` and `v3:data-write`. The creator chooses them at creation, and they do not change later. A row from before the `scopes` column holds `sql:read` only. `GET /internal/api-token/authz` takes the scope that the route needs in its `scope` query parameter. A gateway exchange accepts `sql:read`, `v3:api` and `v3:data-write`, and an absent scope means `sql:read`. An exchange with `resource=/mcp/v3` accepts only `v3:mcp`. Any other pair gets 400. A personal-token exchange caps the max-age at 5 seconds, so a revoke takes effect within 5 seconds. A token without the scope gets 403 with `Cache-Control: no-store`. An MCP token from a personal token that holds `v3:data-write` carries that scope after `mcp:author`; the `put_dataset` and `put_records` tools of insight-v3-core refuse a personal token without it. The gateway JWT of a personal token carries its scopes in the `scope` claim, space-separated. The same scopes also follow `sql_api` in the `roles` claim. Downstream verifiers map `roles` to `token_scopes`, so every service sees the token scopes there. No role check in Insight uses these names, so they grant no role. insight-v3-core reads `v3:data-write` from `token_scopes` on `POST /v1/raw-data`, on `POST /v1/raw-data/batch` and on `PUT` and `DELETE /v1/datasets/{name}`. It refuses a personal token without that scope with 403, and a token without `sub_type` too.

Callback failure contract (issue #2032): `GET /auth/callback` is a browser-facing IdP redirect target, so its failures redirect (`302`) to `default_return_to` with a fixed `auth_error=<reason>` query parameter instead of answering problem+json the user cannot act on. Reasons: `state_expired` (unknown, expired -- the 300 s login-state TTL -- or already-consumed state), `idp_error` (the IdP redirected back with `error=`), `invalid_callback` (missing `code`/`state`), `exchange_failed` (code exchange / id_token validation), `access_denied` (no tenant resolved, no matching person in Identity, or a view-as override naming an unknown person -- still a denial, never a fallback to the caller). The reason strings are a fixed vocabulary -- nothing IdP- or caller-supplied reaches the `Location` header. The SPA consumes `auth_error`, restarts the login for the retryable reasons behind a retry loop guard, and shows an error screen for `access_denied` or repeated failures. Rate-limit (`429`) and internal (`5xx`) responses stay problem+json.

### 3.4 Internal Dependencies

| Dependency Module | Interface Used | Purpose |
|-------------------|----------------|----------|
| Identity Service | REST (SDK client) | Resolve IdP `sub` to `person_id` + tenant memberships at login; `(iss, sub)` resolution for back-channel fallback |
| Audit Service | Redpanda producer | Auth events |
| Permissions service (future) | REST via `authenticator-sdk` in the other direction: it calls session-revoke here | Access-control claims at login (one call); instant claim propagation via revoke |
| nginx gateway | consumer of `/internal/authz` + JWKS | See [Gateway DESIGN](../gateway/DESIGN.md) |

**Dependency Rules** (per project conventions): no circular dependencies; inter-service calls go through SDK clients; `SecurityContext` propagated on in-process calls; consumers of the authenticator depend on `authenticator-sdk`, never the impl crate.

### 3.5 External Dependencies

#### Customer OIDC Provider

| Dependency Module | Interface Used | Purpose |
|-------------------|---------------|---------|
| OIDC Client | OIDC 1.0 (HTTPS) | Code + PKCE exchange, refresh grants, RP-initiated logout, back-channel logout receiver |

#### Redis

| Dependency Module | Interface Used | Purpose |
|-------------------|---------------|---------|
| Session Manager, workers | RESP (TCP/TLS), `redis` crate (tokio, connection-manager) -- the dependency insight already pins | Sessions, mappings, JWTs, indexes, schedule, locks, rate-limit buckets |

### 3.6 Interactions & Sequences

#### Login -- one exchange at the start

**ID**: `cpt-insightspec-seq-auth-login`

**Use cases**: `cpt-insightspec-usecase-auth-login`

**Actors**: `cpt-insightspec-actor-browser-user`, `cpt-insightspec-actor-oidc-provider`

```mermaid
sequenceDiagram
    autonumber
    actor U as Browser
    participant B as Authenticator
    participant I as OIDC IdP
    participant ID as Identity Service
    participant R as Redis

    U->>B: GET /auth/callback?code&state (via nginx, plain proxy)
    B->>I: exchange code (PKCE) -> bearer / id_token / refresh_token
    Note over B: IdP tokens stay HERE, browser never sees them.<br/>Refreshed in background; a definitive refusal later<br/>kills all linked session tokens.
    B->>ID: resolve author: person_id, tenant(s)
    Note over B: access-control claims: ONE call at login to the<br/>permissions service (built later) -- until then<br/>default roles from config
    B->>B: create session: stable session_id (UUIDv7)<br/>+ session token (opaque credential, CSPRNG)<br/>mint linked JWT: sub=person_id, tenant_id, roles,<br/>sub_type=user, sid=session_id, exp=iat+300s
    B->>R: one pipeline: session record + token mapping<br/>+ linked JWT + indexes + refresh schedule
    B-->>U: Set-Cookie __Host-sid=(session token) + 302 to SPA
```

**Description**: The only moment IdP tokens are exchanged. The session-fixation guard (revoke any live session named by an incoming cookie, always generate the new token server-side) runs before session creation. When `override_enabled` and the login carried `__override=<email>`, the effective person is swapped here — after IdP authentication and person resolution, before session creation (DD-AUTH-09).

#### Every API request -- cookie in, JWT out

**ID**: `cpt-insightspec-seq-auth-exchange`

**Use cases**: `cpt-insightspec-usecase-auth-exchange`

**Actors**: `cpt-insightspec-actor-nginx-gateway`

```mermaid
sequenceDiagram
    autonumber
    participant N as nginx gateway
    participant B as Authenticator
    participant R as Redis

    N->>B: GET /internal/authz (subrequest on exchange-cache miss)
    B->>R: GET {asm}:token:{token} -> session_id; load session
    alt no / expired session
        B-->>N: 401 + Cache-Control: no-store
    else JWT age < reissue threshold (4 min)
        B->>R: GET {asm}:jwt:{session_id}
        B-->>N: 200 + X-Gateway-Jwt (stored JWT as-is,<br/>>= 60 s validity left) + Cache-Control: max-age
    else JWT age >= reissue threshold
        B->>B: rebuild claims from session record, sign fresh JWT
        B->>R: SET {asm}:jwt:{session_id} NX EX (stampede-safe)
        B-->>N: 200 + X-Gateway-Jwt (canonical winner) + Cache-Control: max-age
    end
```

**Description**: Two Redis reads on the hot path, behind one HTTP hop that the gateway's exchange cache absorbs.

#### Session refresh -- rotation without churn

**ID**: `cpt-insightspec-seq-auth-refresh`

**Actors**: `cpt-insightspec-actor-browser-user`

```mermaid
sequenceDiagram
    autonumber
    actor U as Browser
    participant B as Authenticator
    participant R as Redis

    U->>B: POST /auth/refresh (cookie = old token)
    B->>R: GET {asm}:token:{old} -> session_id; load session
    alt mapping resolves, under absolute cap
        B->>B: new token = csprng()<br/>new_exp = min(now + ttl, absolute_expires_at)<br/>refresh_at = new_exp - 90s +/- 60s jitter
        B->>R: pipeline: SET {asm}:token:{new} session_id EX new_exp<br/>PEXPIRE {asm}:token:{old} grace_ms<br/>update session expires_at + TTL + ZSET score
        B-->>U: 200 {expires_at, refresh_at} + Set-Cookie (new token)
        Note over B,R: session_id, linked JWT, indexes: UNTOUCHED.<br/>No RENAME, no swap key -- the expiring old<br/>mapping IS the grace window.
    else mapping gone
        B-->>U: 401 + clear cookie
    end
```

**Description**: A stale-but-in-grace cookie still resolves through the old mapping to the same `session_id` and is answered with the current state, no second rotation -- grace semantics carried by a TTL instead of a dedicated key family.

#### Background IdP refresh and the kill path

**ID**: `cpt-insightspec-seq-auth-idp-refresh`

**Use cases**: `cpt-insightspec-usecase-auth-idp-refresh-kill`

**Actors**: `cpt-insightspec-actor-oidc-provider`

```mermaid
sequenceDiagram
    autonumber
    participant W as Refresher (leader)
    participant R as Redis
    participant I as OIDC IdP

    loop every tick
        W->>R: ZRANGEBYSCORE {asm}:idp_refresh_due 0 now
        R-->>W: due session_ids
        par per session, semaphore-capped
            W->>R: acquire per-session lock (rotation safety)
            W->>I: refresh grant (rotating refresh token)
            alt success
                I-->>W: new tokens
                W->>R: store tokens, re-schedule with jitter
            else invalid_grant (definitive)
                W->>R: revoke ALL linked sessions<br/>(standard revoke pipeline: session + JWT + mappings + indexes)
            else transient (timeout / 5xx / 429)
                W->>W: backoff, honor Retry-After, retry later
                Note over W: fail open on transport --<br/>nobody is logged out by a blip
            end
        end
    end
```

**Description**: IdP-side deactivation propagates within about one IdP access-token lifetime with no back-channel logout required. Metrics on outcomes alert before a mass logout, not after.

#### Back-channel logout

**ID**: `cpt-insightspec-seq-auth-back-channel`

**Actors**: `cpt-insightspec-actor-oidc-provider`

```mermaid
sequenceDiagram
    autonumber
    participant I as OIDC Provider
    participant B as Authenticator
    participant R as Redis

    I->>B: POST /auth/oidc/back-channel-logout (logout_token)
    B->>B: validate (sig, iss, aud, iat, events, jti)
    B->>R: SET {asm}:logout_jti:{iss}:{jti} NX EX ...
    alt replay (NX failed)
        B-->>I: 200 (idempotent, no revoke)
    else first delivery
        B->>R: resolve sessions via {asm}:sid_index (or {asm}:sub_index on sub-only fallback)
        B->>R: standard revoke pipeline per session
        B-->>I: 200
    end
```

**Description**: Includes the `jti` replay guard and the documented sub-only blast-radius fallback — resolved via the `{asm}:sub_index` written at login (Identity cannot resolve a bare `sub`, and the logout path must not depend on another service).

#### Service token issuance

**ID**: `cpt-insightspec-seq-auth-service-token`

**Use cases**: `cpt-insightspec-usecase-auth-service-token`

**Actors**: `cpt-insightspec-actor-downstream-service`

```mermaid
sequenceDiagram
    autonumber
    participant S as Service (background job)
    participant B as Authenticator (token listener)
    participant R as Redis

    S->>S: sign assertion: iss=sub=service, aud=authenticator,<br/>jti, exp <= 60s (private key)
    S->>B: POST /internal/token (assertion + tenant=t)
    B->>B: verify signature against registry public keys
    Note over B: reject 400 if no tenant named (tenant isolation)
    B->>R: SET jti NX (replay guard)
    B-->>S: gateway JWT: sub=<service-uuid>, sub_type=service,<br/>sid=service:name, roles per registry,<br/>tenant_id=t (required), TTL 300s, same key + JWKS
    S->>S: cache per tenant, re-request before expiry
```

**Description**: One verification path downstream; onboarding and rotation are gitops PRs against the registry. Service tokens are always tenant-scoped (DD-AUTH-05).

### 3.7 Database schemas & tables

- [ ] `p3` - **ID**: `cpt-insightspec-db-auth-redis`

This module's "database" is Redis. All keys carry the `{asm}:` prefix (authenticator session management) -- owner-prefixed keys on the shared Redis instance, one prefix per module, so operators can identify the owner from the key name. Explicitly absent: **no swap-key family, no RENAME-based rotation, no separate JWT-cache prefix** -- the linked JWT lives under `{asm}:jwt:*` with the same lifecycle as the session.

```mermaid
graph LR
    P[person_id]
    IDX["{asm}:user_sessions:{tenant_id}:{person_id}<br/>ZSET - score = expires_at"]
    S["{asm}:session:{session_id}<br/>HASH"]
    T1["{asm}:token:{token}<br/>STRING -> session_id"]
    T2["{asm}:token:{old_token}<br/>STRING -> session_id (grace TTL)"]
    J["{asm}:jwt:{session_id}<br/>STRING (signed JWT)"]
    SIDX["{asm}:sid_index:{iss}:{idp_sid}<br/>SET of session_id"]
    LS["{asm}:login_state:{state}<br/>HASH (5 min TTL)"]
    LJTI["{asm}:logout_jti:{iss}:{jti}<br/>STRING - replay guard"]
    DUE["{asm}:idp_refresh_due<br/>ZSET - score = refresh due time"]

    P --> IDX
    IDX --> S
    T1 --> S
    T2 -. rotation grace .-> S
    S --- J
    S -. idp sid lookup .-> SIDX
    S -. scheduled refresh .-> DUE
```

#### Key: `{asm}:token:<token>`

**Type**: Redis STRING. Value: `session_id`.

**Purpose**: The rotating credential mapping -- the only thing the cookie value can resolve. Refresh rotation writes the new mapping and shortens the old one's TTL to the rotation grace (`refresh_grace_ms`, default 250 ms); the expiring old mapping **is** the grace window.

**TTL**: session `expires_at` for the live mapping; `grace_ms` (PX) for the superseded one.

#### Key: `{asm}:session:<session_id>`

**Type**: Redis HASH. Keyed by the **stable** `session_id` (UUIDv7), never by the cookie value.

| Field | Type | Description |
|---|---|---|
| `person_id` | String | Internal person identifier |
| `tenants` | String (JSON) | Tenant memberships resolved at login -- the JWT's single `tenant_id` is minted from the first entry |
| `roles` | String (JSON) | Access-control snapshot fetched at login (default roles until the permissions service exists) |
| `idp_iss` | String | OIDC issuer URL |
| `idp_sub` | String | OIDC subject |
| `idp_sid` | String | OIDC `sid` claim (back-channel logout) |
| `id_token` | String | For `id_token_hint` on RP-initiated logout |
| `idp_refresh_token` | String | Current (rotating) IdP refresh token -- background refresh |
| `idp_access_expires_at` | Int (epoch s) | IdP access-token expiry driving the refresh schedule |
| `created_at` | Int (epoch s) | Session creation time |
| `expires_at` | Int (epoch s) | Current session expiry; advanced by `/auth/refresh` |
| `absolute_expires_at` | Int (epoch s) | Hard cap; `min()`-enforced on refresh |
| `user_agent` | String | Captured at login |
| `ip` | String | Captured at login |
| `csrf_token` | String | CSRF token bound to this session |
| `impersonator_person_id` | String | Real principal behind a `__override` view-as session (DD-AUTH-09); empty on normal logins |
| `impersonator_email` | String | Real principal's email on a view-as session; surfaced by `/auth/me` |

**Redis TTL**: matches `expires_at`; re-set on every refresh.

#### Key: `{asm}:jwt:<session_id>`

**Type**: Redis STRING. Value: the full signed gateway JWT.

**Purpose**: The linked JWT -- created in the same pipeline as the session, replaced by the reissue-ahead path with `SET ... NX EX <reissue_after>` (stampede-safe: parallel exchanges converge on one canonical JWT; DD-ROUTER-10), deleted in the same pipeline as the session on revoke.

**TTL**: `jwt_reissue_after_seconds` on NX fill; bounded overall by the session's lifecycle.

#### Key: `{asm}:user_sessions:<tenant_id>:<person_id>`

**Type**: Redis ZSET. Member: `session_id`. Score: `expires_at`.

**Tenant scope**: the key holds the tenant of the session. "Log out everywhere", admin revoke by person, and the back-channel `sub` fallback revoke sessions in one tenant only. Admin revoke uses the tenant of the caller's `SecurityContext`. Indexes from builds that keyed by person only are not read; their sessions expire at their TTL.

**Why ZSET, not SET** (DD-BFF-03): active sessions, expired entries, and inline cleanup are each one `ZRANGEBYSCORE` / `ZREMRANGEBYSCORE`. Rotation never touches this index -- members are stable `session_id`s; only refresh updates the score.

**Cleanup**: session-create trims already-expired members in the same pipeline (same key, so the transaction stays single-slot on Redis Cluster), and the key carries an `EXPIREAT` at the longest member's absolute expiry, applied `NX` then `GT` so it only ever extends. Abandoned indexes self-expire; no keyspace `SCAN` is required anywhere (Redis Cluster has no cluster-wide cursor).

**Upgrade from pre-TTL builds**: indexes written before this scheme carry no TTL, and writer-driven cleanup only reaches indexes a writer touches. Flush `{asm}:*` at upgrade (sessions are ephemeral; users re-login); otherwise pre-upgrade sessions live out their TTL with a possible listing/revocation blind spot.

#### Key: `{asm}:sid_index:<iss>:<idp_sid>`

**Type**: Redis SET of `session_id`.

**Purpose**: Resolve back-channel `logout_token` (`iss` + `sid`) to local sessions. Never churned by rotation.

#### Key: `{asm}:login_state:<state>`

**Type**: Redis HASH. Fields: `pkce_verifier`, `nonce`, `redirect_to`, `override_email` (view-as target, DD-AUTH-09; empty on normal logins). **TTL**: 5 minutes, one-shot. The live count is capped (layer-2 rate limiting).

#### Key: `{asm}:logout_jti:<iss>:<jti>`

**Type**: Redis STRING presence flag, `SET NX`. Replay guard for back-channel logout tokens. **TTL**: `(iat + max_clock_skew + grace) - now`. The same pattern guards `/internal/token` assertion `jti`s (next key).

#### Key: `{asm}:svc_jti:<service>:<jti>`

**Type**: Redis STRING presence flag, `SET NX EX`. One-shot replay guard for RFC 7523 service-token client assertions (DD-AUTH-05): the token issuer sets it the first time a `jti` is seen for a service and rejects any later reuse. **TTL**: the assertion's remaining lifetime plus `service_tokens.clock_skew_leeway_seconds`, so an assertion cannot be replayed within its own validity window and the key expires once it no longer could be accepted.

#### Key: `{asm}:idp_refresh_due`

**Type**: Redis ZSET. Member: `session_id`. Score: IdP access-token expiry minus `idp.refresh_safety_margin_seconds`, **jittered at write** so sessions do not come due in the same second after a deploy or Redis restore.

**Purpose**: The refresher's schedule -- `ZRANGEBYSCORE ... 0 now`, no scanning. Maintained in the same pipelines as the session record.

#### Key: `{asm}:sub_index:<iss>:<idp_sub>`

**Type**: Redis SET of `session_id`. Maintained in the create/revoke pipelines like the sid index.

**Purpose**: Resolve a back-channel `logout_token` that carries only `(iss, sub)` (no `sid`) to the user's sessions — the documented log-out-everywhere fallback.

#### Key: `{asm}:login_state_live`

**Type**: Redis ZSET. Member: OIDC `state`. Score: login-state expiry.

**Purpose**: Counts live `{asm}:login_state:*` entries for the layer-2 login cap (counting via SCAN per login would be pathological). Written/removed in the login-state pipelines; the janitor trims expired members.

#### Key: `{asm}:rl:<class>:<key>`

**Type**: Redis HASH (`tokens`, `ts`), driven by an atomic Lua token-bucket script; self-expiring.

**Purpose**: Layer-2 rate-limit buckets — `{asm}:rl:refresh:<session_id>` and `{asm}:rl:callback:<state>` (DESIGN section 4.4).

#### Keys: `{asm}:leader:<worker>`, `{asm}:refresh_lock:<session_id>`

**Type**: Redis STRING locks (`SET NX PX`).

**Purpose**: Leader election for the refresher/janitor (DD-BFF-09) and the per-session refresh-rotation lock (one-time-use refresh tokens must never race).

### 3.8 Gateway JWT Claim Contract

- [ ] `p2` - **ID**: `cpt-insightspec-design-auth-jwt-claim-spec`

Technical specification of `cpt-insightspec-contract-auth-gateway-jwt` ([PRD section 7.2](./PRD.md#72-external-integration-contracts)). This schema **supersedes DD-ROUTER-05** (identity-only JWT, all authorization downstream): the JWT is the signed, complete description of the request author.

**Header**: `alg: ES256` (see the algorithm decision in [section 5](#resolved-step-07-es256-for-the-gateway-jwt)), `typ: JWT`, `kid` from JWKS.

| Claim | Type | Value |
|---|---|---|
| `sub` | String (UUID) | Internal **person_id**; for a **service token**, a stable per-service UUID (deterministic v5, not a `service:<name>` string) |
| `tenant_id` | String (UUID) | The **single** tenant this token is scoped to -- the sole tenant authority. A user token carries the session's tenant; a service token carries the caller's requested tenant (mandatorily tenant-scoped, DD-AUTH-05). **Required**: a token without a valid `tenant_id` is rejected downstream (no Nil fallback). Multi-tenant-in-token and the `X-Tenant-ID` selector are dropped -- a tenant from the outside world never passes |
| `roles` | String | Space-delimited access-control scopes (OAuth `scope` shape), default `user`; the permissions service's login-time answer later replaces the values, never the shape. Service tokens include `service`. A personal API token carries `sql_api` and then its token scopes (`sql:read`, `v3:api`, `v3:mcp`, `v3:data-write`). (Serialized as a space-delimited string, not a JSON array, so the plugin's `token_scopes` mapping — `as_str().split_whitespace()` — reads it.) |
| `sub_type` | String | `user` for people, `service` for service tokens (maps to `SecurityContext.subject_type`) |
| `sid` | String | **Stable** session id (UUIDv7) -- survives cookie rotations; one id from login to logout for tracing, audit, and the JWT/session linkage. **Service tokens** have no session, so `sid = service:<name>`: a non-empty, stable value that keeps the claim shape fixed (never optional) and correlates a service's issuance in audit/trace |
| `iss` | String | Gateway host issuer URL |
| `aud` | String | `internal-services` |
| `iat` / `exp` | Int | `exp = iat + 60..300 s` (default TTL 300 s) |
| `jti` | String | UUIDv7 |
| `act` | Object, optional | RFC 8693 actor claim. Only a view-as session has it: `{ "sub": "<person id>" }` names the real person, and `sub` is the person the session acts as. Other tokens have no `act`. The claim mapper does not read it; audit emitters read it from the bearer token (`insight_audit::Impersonator::from_context`). |

**SecurityContext alignment (load-bearing).** Downstream gears construct caller identity from claims via the `cf-gears-oidc-authn-plugin` claim mapper into `toolkit_security::SecurityContext`, configured by `claim_mapping`. The claims map 1:1: `sub` → `subject_id` (parsed as a UUID), `tenant_id` → `subject_tenant_id` (**required**), `sub_type` → `subject_type`, `roles` → `token_scopes`. `SecurityContext` is single-tenant by design, which now matches the token exactly: one signed `tenant_id`, no authority/selection split, no bespoke mapping layer.

**Verification at downstream**: signature via JWKS (resolved through OIDC discovery on `iss`), `iss`, `aud`, `exp`, and the required `tenant_id` -- no shared secrets. Mandatory for every service, fail closed, no production disable knob: a gateway misconfiguration that skips auth yields a JWT-less request downstream and a 401 -- an availability bug, never a breach. The gateway's own check is UX and hot-path efficiency, not the security boundary.

### 3.9 Configuration Surface

All tunable via Helm values; defaults chosen so everything holds without touching anything:

| Value | Default | Meaning |
|---|---|---|
| `authenticator.session_ttl_seconds` | `600` (10 min) | Session token / cookie TTL. Extended **only** by the mandatory `POST /auth/refresh` from the SPA -- no sliding on API traffic. Reasonable range 300-600 s. |
| `authenticator.session_absolute_lifetime_seconds` | `28800` (8 h) | Hard cap across refreshes; after it, re-login. |
| `authenticator.session_refresh_safety_margin_seconds` | `90` | Server-supplied `refresh_at = expires_at - margin + jitter` tells the SPA when to call refresh. |
| `authenticator.refresh_jitter_seconds` | `120` | Full jitter window on `refresh_at`, uniform +/- 60 s. Deliberately big: spreads refresh load from NAT'd offices into a uniform trickle *and* keeps an attacker from aligning to the rotation grace window. Late edge keeps >= 30 s of session life with the default margin. |
| `authenticator.jwt_ttl_seconds` | `300` (5 min) | Linked-JWT validity (`exp - iat`). |
| `authenticator.jwt_reissue_after_seconds` | `240` (4 min) | Serve the stored JWT until this age, then reissue ahead of expiry. Must be `< jwt_ttl`; the difference (60 s) is the guaranteed travel margin. |
| `authenticator.default_roles` | `["user"]` | Baked into every JWT from day one; replaced by the permissions service's answer at login once that service exists. |
| `authenticator.idp.refresh_enabled` | `true` | Background refresh of IdP tokens per session. |
| `authenticator.idp.refresh_safety_margin_seconds` | `60` | Refresh IdP tokens this long before their expiry. |
| `authenticator.idp.refresh_concurrency` | `128` | Max in-flight IdP refresh calls from the leader -- politeness toward the customer IdP, not our capacity. |
| `authenticator.idp.no_refresh_token_policy` | `strict` | When the IdP issues no refresh token: `strict` = session capped at the IdP access-token lifetime; `login_only` = sessions live to the absolute cap, killed only by back-channel logout / manual revoke. |
| `authenticator.bootstrap_first_admin` | *(deferred)* | First-admin bootstrap is out of step-04 scope and not implemented — no such config exists in the shipped gear; unknown persons are denied (403). Retained here as design intent for the separate universe-admin initiative (see 4.6). |
| `authenticator.authz_cache_max_age_seconds` | `30` | Upper bound for the gateway-side cookie-to-JWT exchange cache, emitted as `Cache-Control: max-age` on `/internal/authz` 200s (actual value = `min(this, jwt_exp - now - 60 s)`; non-200 = `no-store`). Bounds revocation staleness at the gateway. `0` = per-request checks, instant revocation. |

`authenticator.refresh_grace_ms` (default `250`) -- the TTL applied to the superseded token mapping on rotation; plus the OIDC client settings (`issuer_url`, `client_id`, `client_secret`).

Step-10 additions (all defaulted; the config struct mirrors them 1:1):

| Value | Default | Meaning |
|---|---|---|
| `authenticator.csrf_origins` | `[]` | CSRF `Origin`-allowlist fallback for state-changing `/auth/*`; empty = fail closed (`X-CSRF-Token` required). |
| `authenticator.admin_revoke_roles` | `["session_admin"]` | Gateway-JWT roles authorized to call the admin revoke-by-user operation. |
| `authenticator.backchannel_clock_skew_seconds` | `60` | Tolerated clock skew on the `logout_token` `iat`. |
| `authenticator.backchannel_token_max_age_seconds` | `300` | Acceptability window after `iat`; also sizes the `jti` replay-guard TTL. |
| `authenticator.janitor_interval_seconds` | `30` | Janitor pass interval (leader-elected). |
| `authenticator.idp.refresher_tick_seconds` | `5` | Refresher schedule-poll interval (leader-elected). |
| `authenticator.idp.refresh_due_jitter_seconds` | `30` | ± jitter applied to due-times when written (anti-herding, G5). |
| `authenticator.rate_limit.login_state_max` | `1000` | Cap on concurrent live login states; excess `/auth/login` → 429. |
| `authenticator.rate_limit.refresh_burst` / `refresh_per_minute` | `5` / `6` | Per-session `/auth/refresh` token bucket (burst 0 disables). |
| `authenticator.override_enabled` | `false` | Honor `__override=<email>` on `/auth/login` (view-as, DD-AUTH-09). Dev/demo environments ONLY — never set where real users log in. |
| `authenticator.token_login_enabled` | `false` | Serve `POST /auth/token-login` for stand smoke tests. Off: the route does not exist. The session has no IdP data: no strict cap, no refresh, no RP logout. |
| `authenticator.rate_limit.callback_burst` / `callback_per_minute` | `5` / `10` | Per-state `/auth/callback` token bucket. |
| `authenticator.audit.brokers` | `""` | Redpanda bootstrap servers for audit events; empty = disabled (structured log only). |
| `authenticator.audit.topic` | `insight.audit.events` | The platform audit topic. |
| `authenticator.audit.retention_ms` | `604800000` (7 days) | `retention.ms` the emitter sets when it creates the topic. The topic is the only copy of the events while no consumer drains it (see the Audit Emitter note). `0` = leave the cluster default. Umbrella value: `audit.topicRetentionMs`. |
| `authenticator.audit.replication_factor` | `1` | Replication factor the emitter sets when it creates the topic. Must be 1 or more. Umbrella value: `audit.topicReplicationFactor`. |
| `authenticator.idp.hosts.<host>.display_name` / `.settings` | unset | The chart renders them from `tenants[].displayName` and `tenants[].settings.frontend`. `/auth/me` returns them for the tenant of the session as `tenant_display_name` and `tenant_settings`. A tenant that does not set them gets neither field. |

Each group of `tenants[].settings` has one owner service. The authenticator owns `frontend` (type `TenantFrontendSettings`) and serves it to the SPA through `/auth/me`. Analytics owns `metricCatalog` and `aiAssist` (type `TenantSettings` in the analytics config). Each owner refuses a key of its group that it does not know. The chart gives each service only its own groups.

The config struct mirrors this table 1:1 and deserializes from the gear's config section with `APP__gears__authenticator__config__<field>` env overrides -- the layering the toolkit host already owns (and why the dash-free gear name matters).

#### Service-token settings and registry format (`service_tokens.*`)

Service tokens (DD-AUTH-05) are configured under a nested `service_tokens` section. The registry holds only **public** keys -- not secrets -- so the whole section is gitops-reviewable config (a ConfigMap in the chart, the mounted YAML in compose), never a Secret. Onboarding a service is a PR adding its public key; rotation lists key `n+1` alongside `n`, then drops `n` in a later PR.

| Value | Default | Meaning |
|---|---|---|
| `service_tokens.token_bind_addr` | `0.0.0.0:8093` | Bind address of the dedicated second listener (`POST /internal/token` + `/ready` only, §11.8). Must differ from the main `bind_addr`. |
| `service_tokens.audience` | *(empty; required when services registered)* | Expected `aud` of the client assertion -- the authenticator token endpoint URL the caller is configured with (e.g. `http://<release>-authenticator.<ns>.svc:8093/internal/token`). |
| `service_tokens.assertion_max_lifetime_seconds` | `60` | Cap on the assertion's `exp - iat`; RFC 7523 assertions are short-lived and single-use. |
| `service_tokens.token_ttl_seconds` | `300` | TTL of the issued gateway JWT, matching user tokens so downstream sees one lifetime shape. |
| `service_tokens.clock_skew_leeway_seconds` | `30` | Extra grace on assertion `exp` validation and on the replay-guard TTL. |
| `service_tokens.public_key_dir` | *(empty)* | Directory that relative `public_key_paths` resolve against. Env-overridable so dev/e2e can point it at a generated-key dir without committing key material. |
| `service_tokens.services` | `{}` | The registry: service name -> entry (below). |

Each registry entry names the service's public key(s) either **inline** (`public_keys`, used by prod/gitops -- public keys are not secrets) or by **file** (`public_key_paths`, resolved against `public_key_dir`, used by dev/e2e so no key material is committed); the two are merged. Service tokens are always tenant-scoped (see DD-AUTH-05). Each entry lists the tenant UUIDs the service may mint a token for in `tenants`. The token endpoint refuses a tenant that is not a UUID (400) or not in the list (403):

```yaml
service_tokens:
  token_bind_addr: "0.0.0.0:8093"
  audience: "http://authenticator:8093/internal/token"
  assertion_max_lifetime_seconds: 60
  token_ttl_seconds: 300
  public_key_dir: "/app/keys"          # for relative public_key_paths (dev/e2e)
  services:
    <service-name>:
      # one of (merged): inline PEMs, or file paths under public_key_dir
      public_keys:            # 1..2 SPKI PEM EC public keys (two during rotation)
        - |
          -----BEGIN PUBLIC KEY-----
          ...
          -----END PUBLIC KEY-----
      # public_key_paths: ["<service>.pub.pem"]
      roles: ["service"]      # baked into the token; "service" is always added
      tenants: ["<tenant-uuid>"]  # required; a list or one space-separated string
```

Validation at boot: every registered entry must carry at least one key (inline or by path) and at least one tenant UUID -- each is parsed into a verifier, so a malformed or missing key fails the gear at boot, not on the first request -- and `audience` must be non-empty whenever `services` is non-empty, and `token_bind_addr` must differ from the main `bind_addr`. The assertion `jti` replay guard reuses the `logout_jti` `SET NX EX` pattern under `{asm}:svc_jti:<service>:<jti>` (see 3.7). Dev/compose seed a single `testclient` entry via `public_key_paths`; the keypair is **generated at bring-up** (like the gateway signing key) and never committed. No real registry entry ships in the chart by default.

### 3.10 Gear Anatomy

- [ ] `p3` - **ID**: `cpt-insightspec-design-auth-gear-anatomy`

The authenticator is an idiomatic gears-rust gear -- the same shape the analytics service took -- not a bespoke service:

- **Placement**: insight workspace member `src/backend/services/authenticator/`, package `authenticator`, one binary. Toolkit from the published `cf-gears-*` crates (`cf-gears-toolkit`, `toolkit-auth`, `toolkit-security`, `toolkit-canonical-errors`) -- no git dependencies.
- **Declaration**: `#[toolkit::gear(name = "authenticator", deps = ["types-registry"], capabilities = [rest, stateful])]`. The `rest` capability registers every endpoint through the `OperationBuilder` (no hand-mounted axum routes); every registered operation lands in the generated OpenAPI document. The `stateful` capability owns the IdP refresher and the janitor as platform-lifecycle tasks with the toolkit's two-phase graceful shutdown -- no hand-rolled spawn-and-forget.
- **Auth pipeline split**: `/auth/login|callback|refresh|me` and `/internal/authz` are `.public()` at the pipeline level -- their credential is the session cookie, enforced in the service layer. The admin surface (session revoke by user) is `.authenticated()`: the host's authn-resolver pipeline validates a **gateway JWT** and hands the handler a `SecurityContext` -- the "authenticator verifies its own tokens like any downstream service" symmetry, implemented by the platform.
- **Errors**: no custom error enums at API boundaries; domain errors convert into `CanonicalError` (16 canonical variants), serialized as RFC 9457 `Problem`. `Unauthenticated` maps to 401 (the `auth_request` deny); everything else maps to 5xx and the gateway fails closed. The gateway's Lua error shaping emits problem-details too -- one error format from the edge to the gear.
- **SDK**: the `authenticator-sdk` crate carries the inter-gear contract trait, request/response models, and an optional typed error projection. Consumers (the future permissions service) depend on the SDK only.
- **Type system**: DTOs derive the OpenAPI schema and register through the types registry; any future plugin-shaped extension point (a `SessionStore` backend, IdP-quirk adapters) declares a GTS schema with well-known instances collected at link time.
- **The two-listener wrinkle**: the REST host binds one address; the token listener (`POST /internal/token` only) is a small secondary HTTP server owned by the gear's runnable capability -- cluster-internal, one endpoint, deliberately off the public OpenAPI surface.
- **Wiring**: compose service entry (`authenticator`, own port), multi-stage Dockerfile, Helm chart (deployment + configmap + envFrom secret), CI build-path filter, workspace member -- copy the analytics pattern.
- **Reuse map** (verified in the workspace): OIDC issuer discovery + JWKS fetch/cache + circuit breaker + single-flight exist in oidc-authn-plugin infrastructure (reuse/extract); the S2S token client exists as that plugin's token client (also the model for the *client* side of `/internal/token`); the authorization-code + PKCE client and JWT minting + JWKS *serving* are new builds; Redis comes from the workspace's pinned `redis` crate. The broker adoption (ADR-0003) added no bespoke broker code to the gear: Keycloak runs as the in-stack `insight-keycloak` subchart with realm content applied by keycloak-config-cli (both adopted externals, configuration-as-code only); the roster realm is generated by the seed package's `insight-seed-realm` entry point and reused unchanged by compose, the local sandbox, CI, and the e2e rigs -- one token contract everywhere, which is what let the fakeidp test double be deleted rather than maintained in parallel; the only authenticator code the broker required is the host-keyed issuer map (`issuers.rs`, realm selection by request host).
- **Known collision**: gears-rust contains a docs-only twin (`gears/system/bff` -- PRD/DESIGN/ADRs, zero code) whose design the authenticator substantially implements. Those docs are marked superseded-for-insight (or the authenticator is later upstreamed as their implementation) -- tracked in the gears-rust repo, outside this document.

## 4. Cross-Cutting Concerns

### 4.1 Cookie Hardening

A single helper sets every session cookie; attributes are hard-coded (`__Host-sid`, `HttpOnly`, `Secure`, `SameSite=Strict`, `Path=/`, no `Domain`), only `Max-Age` comes from config (`session_ttl_seconds`, or 0 for clears). A snapshot test asserts the exact `Set-Cookie` header; any other code path setting cookies fails review.

### 4.2 CSRF Defense

`SameSite=Strict` primary; on state-changing `/auth/*` methods, `X-CSRF-Token` constant-time-compared against the session record, with `Origin`-allowlist fallback; both failing yields 403. The CSRF token is generated once per session at login and dies with the session. Empty `csrf_origins` (default) is fail-closed: token required. The SPA fetches the token via `GET /auth/csrf` (echoed by `/auth/me`).

### 4.3 Janitor and Leader Election

Background tasks (janitor, IdP refresher) run on every pod but elect one leader per pass via a Redis lock (TTL slightly longer than the interval) -- DD-BFF-09: no extra K8s objects, Redis is already a hard dependency, a missed pass costs little. The janitor trims `{asm}:login_state_live` and `{asm}:idp_refresh_due` -- both single, well-known keys, so the pass issues no keyspace `SCAN` (Redis Cluster has no cluster-wide cursor). Per-user session indexes need no pass: writers trim them inline and a guarded `EXPIREAT` bounds abandoned keys. Backlog metrics alert if no pod runs a pass for twice the interval.

### 4.4 Rate Limiting

Two layers by design: the gateway carries the coarse per-IP flood guard (`limit_req`, order of 60 r/min with generous burst -- legitimate steady-state traffic is smooth by construction thanks to the big refresh jitter). The authenticator owns the precise layer: a Redis token bucket keyed by session/user, and the login-state cap (default 1000 live `{asm}:login_state:*` entries per pod, 429 beyond) that stops a slow-trickle Redis-exhaustion attack the edge cannot see. Both run before any expensive work and emit metrics.

### 4.5 Key Rotation

JWT signing keys are a plain mounted secret (`current` + optional `previous`); rotation = update the secret and re-read (or roll pods). JWKS publishes both kids during the overlap; downstream JWKS caches refresh on unknown `kid`. The operator runbook keeps `previous` published for at least `jwt_ttl + downstream JWKS cache age` (about 65 minutes with the defaults) before removal.

### 4.6 Bootstrap Guardrails

**Deferred out of step 04 (implementation note).** First-admin bootstrap (DD-AUTH-08) is **not implemented** and no `bootstrap_first_admin` config exists in the shipped gear. An unknown person is simply denied (403, audited `login_denied_unknown_person`); local development seeds the persons table, and populating persons for real installs plus any "universe admin" designation is owned by a separate initiative (the INSTALLER / universe-admin work). The design intent below is retained as the record for that later work.

### 4.7 Observability

Metrics (Prometheus):

- `auth_login_total{result}` -- ok / fail / state_mismatch / bootstrap_admin
- `auth_refresh_total{result}` -- ok / grace / expired / past_cap
- `auth_exchange_total{result}` -- ok / reissued / unauthenticated
- `auth_exchange_duration_seconds` -- histogram (the 5 ms p95 NFR)
- `auth_session_active` -- gauge
- `idp_refresh_total{result}` -- ok / transient / invalid_grant
- `idp_refresh_consecutive_failures` -- gauge (alert before the mass logout)
- `service_token_issued_total{service, result}`
- `auth_janitor_removed_total`, `auth_janitor_backlog_size`

With the gateway exchange cache, the authenticator sees only cache **misses** (roughly one per session per cache window per gateway pod); per-request visibility lives in the gateway's access logs.

Logs (structured JSON): every auth event with correlation id, `session_id`, `person_id`, tenants. Never log cookies, raw tokens, or refresh tokens.

Audit (via Audit Service): the full event list in `cpt-insightspec-nfr-auth-audit`.

## 5. Design Decisions

### Inherited decisions

Decisions that predate this spec, recorded here with their original IDs (code and earlier sections reference them):

- **DD-BFF-01 -- Opaque session vs JWT cookie**: opaque server-side session, instant revocation, nothing portable in the browser. Unchanged.
- **DD-BFF-02 -- Explicit session refresh, no sliding TTL**: only `POST /auth/refresh` extends the session; API traffic never does. Unchanged (TTL default now 600 s).
- **DD-BFF-03 -- ZSET for the user-session index**: score = expiry makes listing and inline cleanup O(log N). Unchanged; members are now stable `session_id`s, so rotation no longer touches the index at all.
- **DD-BFF-09 -- Workers coordinate via Redis lock**: one leader per pass, no extra K8s objects. Unchanged; now also covers the IdP refresher.
- **DD-ROUTER-03 -- Redis-backed JWT storage (not in-memory)**: multi-pod correctness and single-DEL invalidation. Unchanged in spirit; the key is now `{asm}:jwt:<session_id>` with a login-time fill instead of `router:jwt_cache:{sid}` with a lazy fill.
- **DD-ROUTER-09 -- JWT storage size cap**: bounded by per-entry TTL plus Redis `allkeys-lru`; losing an entry only costs a re-sign. Unchanged.
- **DD-ROUTER-10 -- Fill uses `SET ... NX EX`**: parallel reissues converge on one canonical JWT per session per window. Unchanged, applied to the reissue-ahead path.

### Superseded decisions

- **DD-ROUTER-05 (identity-only JWT, all authorization downstream) -- SUPERSEDED** by DD-AUTH-04: the JWT now carries a single `tenant_id` and `roles`; downstream services still make the final authorization decision, but from signed claims instead of per-request identity lookups and unsigned tenant headers.
- **The BFF spec's "no IdP token refresh in v1" carve-out -- SUPERSEDED** by DD-AUTH-03: the authenticator stores and background-refreshes IdP tokens; sessions die on definitive IdP refusal.
- **DD-BFF-10's swap-key rotation pipeline -- SUPERSEDED** in mechanism by DD-AUTH-02 (the grace *semantics* are preserved by the old mapping's TTL; the rotation, grace, and jitter *intent* of DD-BFF-10 carries over with the bigger jitter window).
- **The single-binary gateway NFR -- deliberately retired**: it existed to avoid a hop between auth and routing; this architecture reintroduces the hop deliberately and absorbs it with the gateway-side exchange cache.

### DD-AUTH-01: JWT Minted at Login, Linked 1:1 to the Session

**Decision**: The gateway JWT is created at `/auth/callback` in the same pipeline as the session, stored at `{asm}:jwt:<session_id>`, served as-is while under the reissue age, and reissued ahead of expiry.

**Why**:
- The hot path becomes two Redis reads -- no signing, no claim rebuilding per request.
- The reissue-ahead margin guarantees every served JWT at least 60 s of validity -- a queued, retried, or multi-hop request still verifies downstream (this is also what lets user-context fan-out forward the same JWT).
- Session and JWT share one lifecycle: one pipeline creates both, one pipeline revokes both -- no cache-invalidation choreography.

**Consequences**: Claims are a login-time snapshot (see DD-AUTH-07). Reissue keeps `sid` and claims stable, refreshing only `iat`/`exp`/`jti`.

### DD-AUTH-02: Session Identity / Credential Split

**Decision**: Stable `session_id` (UUIDv7) as the universal server-side key and JWT `sid`; the cookie value is only an `{asm}:token:<token>` mapping. Rotation = write new mapping + let the old one expire after `grace_ms`. No `RENAME`, no ZSET member replacement, no sid-index churn, no dedicated swap/grace key family.

**Why**:
- Conflating cookie value = session id = Redis key = `sid` claim was the actual bug behind the earlier design's stale-`sid` problem and heavyweight rotation pipeline.
- The expiring old mapping *is* the grace window -- one fewer key family, one fewer failure mode.
- Audit and tracing get one id from login to logout instead of a chain of rotated ones.

**Consequences**: Token theft detection stays probabilistic (rotation + jitter make reuse noisy); the grace path returns current state without re-rotating, so races cannot churn tokens.

### DD-AUTH-03: Background IdP Token Refresh

**Decision**: Store the IdP refresh token at login; a leader-elected worker refreshes ahead of IdP expiry off the `{asm}:idp_refresh_due` schedule; `invalid_grant` kills all linked sessions; transport failures retry forever without killing anything; `no_refresh_token_policy` governs IdPs that issue no refresh token.

**Why**:
- A session must not outlive the IdP's willingness to vouch for the user; back-channel logout is optional in the wild, so the refresher is the guaranteed deactivation path.
- Fail-open on transport / fail-closed on verdict: a five-minute IdP blip must not log out the installation, but a revoked user must be gone within about one IdP access-token lifetime.
- The schedule ZSET (with write-time jitter) plus a per-session rotation lock plus a politeness semaphore handle scale and one-time-use refresh-token rotation safely.

**Consequences**: New requirement on the customer IdP (refresh tokens / `offline_access`) recorded in the OIDC provider contract. New metrics alert on rising transient failures before sessions start dying at their caps.

### DD-AUTH-04: Tenants and Roles in the JWT

**Decision**: The JWT carries a **single** signed `tenant_id` (the only tenant authority) and `roles` from day one. There is **no** per-request tenant selection: the token names exactly one tenant, minted from the session. (An earlier cut carried `tenants[]` plus an `X-Tenant-ID` selector validated downstream; that was dropped in step 07 — multi-tenant-in-token "leads to errors mostly and may not be used at all", and the single-tenant shape matches `SecurityContext` and the upstream plugin's `subject_tenant_id` 1:1, with no bespoke selection middleware.)

**Why**:
- Headers are not signed; an unsigned `X-Insight-Tenant-Id`/`X-Tenant-ID` as a trust source is exactly the anti-pattern this design deletes. With a single signed `tenant_id` there is nothing for an outside header to select — a tenant from the outside world never passes, full stop.
- One signed `tenant_id` maps directly to the plugin's `subject_tenant_id` (required), so the whole authority/selection split — and the 400/403 selector logic it needed downstream — disappears.
- Fixing the claim shape now means the permissions service later changes claim values, never the contract; downstream services code against the final shape from day one.

**Consequences**: Membership and role changes propagate on re-login; the instant lever is session revocation (the permissions service calls the admin revoke on grant change). Switching the active tenant in the UI is a re-login / new token rather than a per-request selector. If a future need for multi-tenant fan-out appears, it is a downstream-only change (per-tenant tokens), not a claim-contract change.

### DD-AUTH-05: Service Tokens via RFC 7523 Assertions and a Public-Key Registry

**Decision**: `POST /internal/token` accepts `private_key_jwt` assertions verified against a gitops-reviewable registry (service name, public keys, roles); output is a normal gateway JWT with a stable per-service UUID `sub` (deterministic v5) and `sub_type = service` (the `service:<name>` string survives only as the human-readable `sid`). **Service tokens are always tenant-scoped**: the request must name a tenant; one that names none is rejected `400 tenant_required`. There is no cross-tenant service token and no per-service tenant flag.

**Why**:
- Against static client secrets: no secret in transit, rotation is a reviewable PR shipping key n+1 alongside n.
- Against K8s ServiceAccount projected tokens: those bind auth to k8s (compose/e2e need a parallel mechanism) and couple the authenticator to the apiserver -- a good v2 convenience layer, wrong base.
- Against mTLS/SPIFFE: strongest story, but drags in cert infra or a mesh for a handful of services.
- One verification path downstream; the permissions service's authenticated path to session-revoke falls out for free (its registry entry grants the revoke role).
- **Mandatory tenant** enforces tenant isolation for machine work: every service token is scoped to the tenant it acts on, so a downstream service sees the same single-`tenant_id` authority contract for user and service traffic. This **supersedes NGINX_BFF.md §10 G1's "no tenants claim = cross-tenant service work"** -- where a service legitimately needs to fan out across tenants, it requests one token per tenant. Where the service gets its tenant is the service's concern.

**Consequences**: No key material is committed -- dev/e2e generate a throwaway keypair at bring-up (like the gateway signing key) and reference its public half via `public_key_paths`; the flow is identical outside k8s. Assertion `jti` replay uses the existing `SET NX` pattern. A future genuinely cross-tenant service (should one arise) would need an explicit new decision, not a silent unscoped token.

### DD-AUTH-06: Two Listeners for Two Internal Surfaces

**Decision**: Main listener (`/auth/*`, JWKS, `/internal/authz`) network-scoped to gateway pods; a second, single-endpoint listener for `/internal/token` reachable from app-namespace service pods. The token listener is a small secondary server owned by the runnable capability, off the public OpenAPI surface.

**Why**: The two internal endpoints have different legitimate callers; only nginx ever needs the exchange, while services must reach the token endpoint themselves. NetworkPolicies per listener are defense-in-depth around the credential checks, not the authentication.

**Consequences**: One host-model wrinkle (the REST host binds one address) resolved inside the gear; compose/dev without NetworkPolicies still holds via edge 404 + credential checks.

### DD-AUTH-07: Access-Control Claims Fetched Once, at Login

**Decision**: Permissions are stored and managed in a separate service (built later). The authenticator makes one request to it at login, bakes the answer into the session record and the linked JWT, and never asks again for that session's lifetime. Until it exists, `default_roles` apply.

**Why**: Keeps the authenticator out of the authorization business; keeps the hot path free of permission lookups; the instant-propagation lever (revoke sessions on grant change) is already in the design and becomes part of the permissions service's contract from day one.

**Consequences**: Worst-case staleness = the 8 h absolute cap, in practice bounded by revoke-on-change. If login-time-only ever proves too stale, re-fetching on JWT reissue (once per TTL) is a drop-in upgrade inside the authenticator -- no contract change.

### DD-AUTH-08: Empty-Table First-Admin Bootstrap plus INSTALLER

**Status: DEFERRED — not implemented in step 04.** First-admin bootstrap and RBAC/ACL are carved out to a separate universe-admin initiative; the shipped gear denies unknown persons (403) and local dev seeds the persons table. The decision below is retained as the record for that later work.

**Decision**: Ship both bootstrap ways: guardrailed empty-table first-admin (on by default, off-switchable) and the INSTALLER as the documented production path.

**Why**: An empty persons table otherwise deadlocks every fresh install (a known operational scar); way 1 makes dev/demo installs self-healing; way 2 formalizes seeding that must happen anyway and closes way 1's window by populating the table.

**Consequences**: The documented race ("first colleague to log in wins the universe") is bounded to IdP-authenticated principals on an empty install and is loudly audited; security-sensitive installs disable it.

### DD-AUTH-09: View-As Override at Session Mint, Gated by an Environment Flag

**Decision**: Restore the operator "view the dashboard as another user" facility (`?__override=<email>`, issue #1941) inside the authenticator, at the only legitimate seam: the target email is stored with the transient login state at `/auth/login` and applied at `/auth/callback` — after full IdP authentication and person resolution — by resolving the target through the same Identity lookup and minting the session + linked JWT for the target. Gated by a single `override_enabled` flag, default `false`, wired through Helm; no per-user allowlist.

**Why**: The gateway hardening made viewer identity exclusively gateway-authored (inbound `X-Insight-*` stripped), which correctly killed the old client-side override; the replacement must therefore act where identity is authored. All decision inputs are server-side (flag, login-state value, person store) — the parameter itself is never trusted as identity, so the spoofing hole stays closed. A per-user allowlist is deliberately absent: roles are `default_roles` until the permissions service exists, so the flag marks the whole *environment* (dev/demo) as impersonation-capable instead of pretending to per-user authorization we cannot yet enforce. Once DD-AUTH-07 lands, the gate can become a role check without changing the flow.

**Consequences**: The session behaves as the target everywhere downstream (JWT `sub`, scope, session index) — that is the point. The record keeps `impersonator_*` fields and the real `idp_sub`/`idp_sid`/refresh token, so audit attribution, back-channel logout, and the background refresher keep targeting the real principal's IdP grant; the session is additionally indexed under the impersonator's `{asm}:user_sessions:*` (scored at the absolute cap — rotation only re-scores the target's index) so revoke-by-person against the real principal reaches it, and the real principal may list/revoke it as their own. `/auth/me` exposes `impersonator_email` for the SPA's "viewing as" banner. An unknown target is denied 403 (audited to the durable sink, not just the log), never silently ignored. Only a caller with the `admin` role may use the override. Only a caller with the `owner` role may view as an owner. Identity resolves the target only in the tenant of the caller's token, so a person of another tenant does not resolve. An accepted sharp edge remains: compromise of an admin account grants impersonation of any person of that tenant who is not an owner. This is why the default is `false` at every layer.

### DD-AUTH-10: Single-Slot Session Keyspace (`{asm}:` Hash Tag)

**Decision**: The session-management key prefix is the Redis Cluster hash tag itself: every key starts with `{asm}:`, so all session keys hash to one cluster slot. In key names in this document, `{asm}` is literal text and `<name>` is a value.

**Why**: The store's guarantees rest on multi-key atomics — the `MULTI/EXEC` create/revoke pipelines, the 4-key rotation CAS, and the guarded refresh store — and Redis Cluster only permits them within one slot. A shared tag preserves every one of them verbatim. Finer-grained tags cannot work here: the token→session lookup knows only the cookie token (no tag derivable), and the refresh schedule and login-state cap are deliberately global structures. Sharding is not the goal — auth traffic is orders of magnitude below one shard's capacity — cluster support is about HA and infra standardization, and a replica-backed slot preserves both.

**Consequences**: All `{asm}:*` data lives on one shard, including the rate-limit buckets (single-key scripts that could shard; co-located for naming consistency, revisit only if that shard ever runs hot). On standalone Redis the braces are inert characters. The rename is deliberately not backward compatible: pre-rename keys are unreachable and age out via their TTLs; live sessions drop once at rollout and users re-login.

### RESOLVED (step 07): ES256 for the Gateway JWT

**Decision: mint ES256 (ECDSA P-256 / SHA-256).** Downstream verification (step 07) is done by the **upstream `cf-gears-oidc-authn-plugin`**, which resolves the JWKS through `jsonwebtoken`'s EC-capable `jwk::JwkSet` — so it validates EC keys natively. ES256 is the right default: 64-byte signatures and fast verification, and the gateway JWT rides in an HTTP header on **every** downstream request, so those bytes and cycles are paid per call. `none` is always rejected; the plugin's `supported_algorithms` is pinned to `["ES256"]`.

(An earlier step-07 cut briefly fell back to RS256 because the insight-local *fork* of the plugin used `cf-gears-toolkit-auth`'s RSA-only JWKS parser. That fork has been dropped in favour of the published plugin; the toolkit-auth RSA-only limitation is now tracked purely as an upstream enhancement in constructorfabric/gears-rust#4215 and no longer constrains this design.)

The authenticator's Key Store loads a mounted PKCS#8 **EC P-256** private key (`current.pem` + optional `previous.pem`); the `kid` is the RFC 7638 EC JWK thumbprint (stable, no manifest); `/.well-known/jwks.json` publishes the EC public keys (`kty=EC`, `crv=P-256`, `x`/`y`).

**Discovery front (deployment note).** The plugin resolves the JWKS via OIDC **discovery** (`{issuer}/.well-known/openid-configuration` → `jwks_uri`), not from a directly-configured JWKS URL, and its runtime URL policy is **https-only**. So the authenticator also serves `GET /.well-known/openid-configuration` (a minimal doc: `issuer` + `jwks_uri`, both derived from `gateway_issuer`), and in production the issuer is a real https origin. In local dev / the step-07 e2e — which run over http — a tiny TLS front (self-signed cert, trusted by downstream via `http_client.custom_ca_certificate_paths`) terminates https for the well-known endpoints, so the real (https-only) code path is exercised rather than a dev-only insecure toggle. (The RFC 7523 service-token *client assertions* stay ES256 too — verified against the services' own EC keys in the registry, not via the plugin's JWKS.)

## 6. Traceability

- **PRD**: [PRD.md](./PRD.md)
- **Sibling**: [Gateway DESIGN](../gateway/DESIGN.md) -- the nginx edge: routing, exchange cache, subrequest contract consumer
- **ADRs**: [specs/ADR/](./specs/ADR/) -- 0001 (per-environment IdP, superseded), 0002 (real IdP on deployed stands), 0003 (Keycloak identity broker, configured as code); further decisions captured inline in section 5 until extracted
- **Decision document**: the nginx + authorization analysis (workspace-level) that mandated this architecture
