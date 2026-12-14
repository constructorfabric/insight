---
status: proposed
date: 2026-09-07
---

# ADR-0002: A Static Ingest Token Instead of the Platform OIDC Path


<!-- toc -->

- [Context and Problem Statement](#context-and-problem-statement)
- [Decision Drivers](#decision-drivers)
- [Considered Options](#considered-options)
- [Decision Outcome](#decision-outcome)
  - [Consequences](#consequences)
  - [Confirmation](#confirmation)
- [Pros and Cons of the Options](#pros-and-cons-of-the-options)
  - [TBD](#tbd)
- [Traceability](#traceability)

<!-- /toc -->

**ID**: `cpt-insightspec-v3-adr-static-ingest-token`
## Context and Problem Statement

TBD

## Decision Drivers

* TBD

## Considered Options

* TBD

## Decision Outcome

Ingest authenticates with a static per-instance token, sent in an `X-Insight-Token` header, instead of the platform OIDC path.

A request without `X-Insight-Token` can also carry the gateway token of an administrator in `Authorization`. The gateway gives that token to a session or to a personal API token that holds `v3:data-write`. The service takes a write slot, then asks identity for the role of the caller. It refuses a caller who is not an administrator with 403. It also refuses a personal API token whose gateway JWT does not name `v3:data-write` in the `scope` claim. A request that carries `X-Insight-Token` uses only that token.

### Consequences

* TBD

### Confirmation

TBD

## Pros and Cons of the Options

### TBD

* TBD

## Traceability

- **PRD**: [PRD.md](../PRD.md)
- **DESIGN**: [DESIGN.md](../DESIGN.md)
