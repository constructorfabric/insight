---
status: accepted
date: 2026-12-21
---

# ADR-0011: insight-v3-core Runs as a Second Gear in the Analytics Binary

<!-- toc -->

- [Context and Problem Statement](#context-and-problem-statement)
- [Decision Drivers](#decision-drivers)
- [Considered Options](#considered-options)
- [Decision Outcome](#decision-outcome)
  - [Consequences](#consequences)
  - [Confirmation](#confirmation)
- [Pros and Cons of the Options](#pros-and-cons-of-the-options)
  - [Keep a separate service](#keep-a-separate-service)
  - [Move the code into the analytics gear](#move-the-code-into-the-analytics-gear)
  - [Link v3 as a second gear](#link-v3-as-a-second-gear)
- [Traceability](#traceability)

<!-- /toc -->

**ID**: `cpt-insightspec-v3-adr-second-gear-in-analytics`

**Supersedes**: [ADR-0001](./0001-separate-service.md) (`cpt-insightspec-v3-adr-separate-service`).

## Context and Problem Statement

Two services, analytics and `insight-v3-core`, read metrics from the same warehouse. Each has its own metric catalogue, drilldown, identity client, MCP server and Anthropic client. Tenant isolation must be built and kept in both. The merge must not stop the old service until the new path runs on a stand, so that a rollback stays possible.

## Decision Drivers

* One service owns metric reads, so one tenant model protects all of them.
* Each step of the merge is small and can be rolled back.
* Analytics behaves the same until an operator turns v3 on.
* The two route tables collide: v3 `/v1/metrics/{id}` and analytics `/v1/metrics/{metric_key}`. #4610 deleted the analytics `/v1/metrics` routes, so the collision is gone. The `/v3` route prefix stays for the gateway rewrite.

## Considered Options

* Keep `insight-v3-core` as a separate service.
* Move the v3 code into the analytics gear at once.
* Link `insight-v3-core` as a library and run it as a second gear in the analytics binary.

## Decision Outcome

Chosen option: "Link v3 as a second gear", because it puts both in one process and does not stop the old service.

* `insight-v3-core` has a library target. The standalone binary uses the same library.
* The analytics binary marks itself a second-gear host. In that host, the gear is off when its config section is absent or `enabled` is false.
* An enabled second gear needs `route_prefix`. Analytics uses `/v3`. The prefix goes on the routes and on the registered OpenAPI paths, so the gateway matches auth on the full path.
* The gear keeps its own config section, ClickHouse and MariaDB pools, migration ledger (`insight_v3`) and MCP port.
* Later change (#4714): the standalone binary, its chart and the second-gear host marker are deleted. The gear is a library only, and the second-gear rules always apply.
* `analytics migrate` and `analytics check` include the gear only when it is on.

Later steps of EPIC #4588 move the traffic, change the authentication, delete the old service and add tenant isolation.

### Consequences

* Good, because the old service and its subchart keep working, so a rollback is one flag.
* Good, because later steps can call v3 code in the same process.
* Bad, because the analytics binary grows by the v3 dependencies, also when the gear is off.
* Bad, because two metric catalogues stay until a later step joins them.

### Confirmation

* With the shipped analytics config, the v3 gear is off and analytics serves only its own routes.
* With the gear on, every v3 operation is served under `/v3`, and none at the root.
* Without the prefix, the two route tables do not fit in one router. #4610 deleted the analytics `/v1/metrics` routes, so this criterion no longer applies.
* An enabled second gear with an empty `route_prefix` fails `analytics check`.

## Pros and Cons of the Options

### Keep a separate service

* Good, because nothing changes.
* Bad, because two services need the same tenant isolation.

### Move the code into the analytics gear

* Good, because the result is one gear.
* Bad, because one large change has no rollback, and the old service stops at once.

### Link v3 as a second gear

* Good, because it meets all drivers.
* Bad, because the prefix and the second ledger stay until the merge ends.

## Traceability

- **PRD**: [PRD.md](../PRD.md)
- **DESIGN**: [DESIGN.md](../DESIGN.md)
