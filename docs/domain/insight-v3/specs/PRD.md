---
status: draft
date: 2026-09-07
---

> [!NOTE]
> Keep this PRD very brief — short sections, no filler.

# PRD -- Insight v3 Core Service

<!-- toc -->

- [1. Overview](#1-overview)
  - [1.1 Purpose](#11-purpose)
  - [1.2 Background / Problem Statement](#12-background--problem-statement)
  - [1.3 Goals (Business Outcomes)](#13-goals-business-outcomes)
  - [1.4 Glossary](#14-glossary)
- [2. Actors](#2-actors)
  - [2.1 Human Actors](#21-human-actors)
  - [2.2 System Actors](#22-system-actors)
- [3. Operational Concept & Environment](#3-operational-concept--environment)
  - [3.1 Module-Specific Environment Constraints](#31-module-specific-environment-constraints)
- [4. Scope](#4-scope)
  - [4.1 In Scope](#41-in-scope)
  - [4.2 Out of Scope](#42-out-of-scope)
- [5. Functional Requirements](#5-functional-requirements)
  - [5.1 Data Ingestion](#51-data-ingestion)
  - [5.2 Identity Resolution](#52-identity-resolution)
  - [5.3 Access Control](#53-access-control)
  - [5.4 Metrics, Widgets and Dashboards](#54-metrics-widgets-and-dashboards)
  - [5.5 AI](#55-ai)
  - [5.6 Ingestion Status](#56-ingestion-status)
  - [5.7 Platform Usage](#57-platform-usage)
  - [5.8 Alerts](#58-alerts)
  - [5.9 Query Optimization](#59-query-optimization)
  - [5.10 Data Access](#510-data-access)
- [6. Non-Functional Requirements](#6-non-functional-requirements)
  - [6.1 NFR Inclusions](#61-nfr-inclusions)
  - [6.2 NFR Exclusions](#62-nfr-exclusions)
- [7. Public Library Interfaces](#7-public-library-interfaces)
  - [7.1 Public API Surface](#71-public-api-surface)
  - [7.2 External Integration Contracts](#72-external-integration-contracts)
- [8. Use Cases](#8-use-cases)
- [9. Acceptance Criteria](#9-acceptance-criteria)
- [10. Dependencies](#10-dependencies)
- [11. Assumptions](#11-assumptions)
- [12. Risks](#12-risks)

<!-- /toc -->

## 1. Overview

### 1.1 Purpose

### 1.2 Background / Problem Statement

### 1.3 Goals (Business Outcomes)

- Easy to add new data, or write a connector to get new data.
- Easy to create metrics.
- Easy to create new widgets.
- Easy to create new dashboards.
- Easy to create new alerts.
- Ability to use your own AI (LLM, Claude) via CLI/MCP.

### 1.4 Glossary

| Term | Definition |
|------|------------|
| Quality vector | One of the five axes Constructor Fabric measures quality on: Efficiency, Reliability, Performance, Security, Versatility, in that priority order |
| North-star metric | The single primary indicator for a quality vector |
| Reference organization | The synthetic sizing baseline used when measuring against a threshold |

## 2. Actors

### 2.1 Human Actors

#### Dashboard Author

**ID**: `cpt-insightspec-v3-actor-dashboard-author`

**Role**: Creates metrics, widgets and dashboards.
**Needs**: TBD

### 2.2 System Actors

#### External Connector

**ID**: `cpt-insightspec-v3-actor-external-connector`

**Role**: Sends data in via the API.

#### Internal Connector

**ID**: `cpt-insightspec-v3-actor-internal-connector`

**Role**: An Insight connector, sending the data it syncs over the same contract.

## 3. Operational Concept & Environment

### 3.1 Module-Specific Environment Constraints

TBD

## 4. Scope

### 4.1 In Scope

TBD

### 4.2 Out of Scope

TBD

## 5. Functional Requirements

### 5.1 Data Ingestion

#### Accept Data Over the API

- [ ] `p1` - **ID**: `cpt-insightspec-v3-fr-accept-data`

The system **MUST** accept data of any shape sent to it over the API.

**Actors**: `cpt-insightspec-v3-actor-external-connector`, `cpt-insightspec-v3-actor-internal-connector`

#### Write Connectors in Realtime

- [ ] `p1` - **ID**: `cpt-insightspec-v3-fr-write-connectors`

The system **MUST** let a connector be written and start sending data without a release.

**Actors**: `cpt-insightspec-v3-actor-external-connector`, `cpt-insightspec-v3-actor-internal-connector`

#### First-Class Connectors

- [ ] `p2` - **ID**: `cpt-insightspec-v3-fr-first-class-connectors`

The system **MUST** support first-class connectors, such as a GitHub mirror.

**Actors**: `cpt-insightspec-v3-actor-external-connector`, `cpt-insightspec-v3-actor-internal-connector`

### 5.2 Identity Resolution

TBD

### 5.3 Access Control

TBD

### 5.4 Metrics, Widgets and Dashboards

Dashboard ownership, private dashboards and sharing, personal folders and owner-scoped tags are detailed in the [Dashboard Ownership and Sharing PRD](./sharing/PRD.md) and [technical design](./sharing/DESIGN.md); they narrow who sees a dashboard, a folder and a tag below.

#### Create Metrics in Realtime

- [ ] `p1` - **ID**: `cpt-insightspec-v3-fr-create-metrics`

The system **MUST** let a metric be created from ingested data in realtime.

**Actors**: `cpt-insightspec-v3-actor-dashboard-author`

#### Create Metrics for a Stand

- [ ] `p2` - **ID**: `cpt-insightspec-v3-fr-metrics-for-stand`

The system **MUST** let metrics be created for a stand.

**Actors**: `cpt-insightspec-v3-actor-dashboard-author`

#### Create Widgets in Realtime

- [ ] `p1` - **ID**: `cpt-insightspec-v3-fr-create-widgets`

The system **MUST** let a widget be created in realtime.

**Actors**: `cpt-insightspec-v3-actor-dashboard-author`

#### Create Dashboards in Realtime

- [ ] `p1` - **ID**: `cpt-insightspec-v3-fr-create-dashboards`

The system **MUST** let a dashboard be created in realtime.

**Actors**: `cpt-insightspec-v3-actor-dashboard-author`

#### Organise Dashboards into Folders

- [ ] `p2` - **ID**: `cpt-insightspec-v3-fr-dashboard-folders`

The system **MUST** let dashboards be kept in named folders, one level deep. A folder can be created, renamed and deleted; a dashboard sits in at most one folder, or in none; deleting a folder leaves its dashboards in none. Everyone who can see dashboards sees the same folders, and the AI can list folders, create one and move a dashboard between them.

**Actors**: `cpt-insightspec-v3-actor-dashboard-author`

#### Tag Dashboards

- [ ] `p2` - **ID**: `cpt-insightspec-v3-fr-dashboard-tags`

The system **MUST** let a dashboard carry several tags and let the dashboard list be narrowed to those carrying any of the chosen tags, inside a folder or across all of them. A tag comes into being when it is first applied and goes away when no dashboard carries it. Everyone who can see dashboards sees the same tags, and the AI can list tags, filter by them and set a dashboard's tags.

**Actors**: `cpt-insightspec-v3-actor-dashboard-author`

#### Pin and Duplicate Dashboards

- [ ] `p2` - **ID**: `cpt-insightspec-v3-fr-dashboard-pins`

The system **MUST** let each person pin dashboards to their own Pinned list and unpin them; pins are personal, so one person's pins never show for another. The system **MUST** let a dashboard be duplicated under a new name, keeping its content, folder and tags.

**Actors**: `cpt-insightspec-v3-actor-dashboard-author`

### 5.5 AI

#### Answer a Question

- [ ] `p1` - **ID**: `cpt-insightspec-v3-fr-ai-answer`

The chat **MUST** answer a specific question about the data.

**Actors**: `cpt-insightspec-v3-actor-dashboard-author`

#### Create Through the Chat

- [ ] `p1` - **ID**: `cpt-insightspec-v3-fr-ai-create`

The chat **MUST** be able to create a metric, a widget, a dashboard or an alert.

**Actors**: `cpt-insightspec-v3-actor-dashboard-author`

#### Add Your Own Context

- [ ] `p2` - **ID**: `cpt-insightspec-v3-fr-ai-context`

The chat **MUST** read context a team writes for itself — what its metrics mean, which tables to
prefer, the words it uses — and answer in those terms.

**Actors**: `cpt-insightspec-v3-actor-dashboard-author`

### 5.6 Ingestion Status

TBD

### 5.7 Platform Usage

#### Popular Dashboards and Widgets

- [ ] `p2` - **ID**: `cpt-insightspec-v3-fr-usage-popular`

The system **MUST** report which dashboards and widgets are opened, how often, and by how many people.

**Actors**: `cpt-insightspec-v3-actor-dashboard-author`

#### Popular Questions

- [ ] `p2` - **ID**: `cpt-insightspec-v3-fr-usage-questions`

The system **MUST** report which questions are asked of the chat.

**Actors**: `cpt-insightspec-v3-actor-dashboard-author`

### 5.8 Alerts

The first-release scope and proposed behavior are detailed in the [Metric Alerts PRD](./alerts/PRD.md) and [technical design](./alerts/DESIGN.md).

#### Create Alerts in Realtime

- [ ] `p2` - **ID**: `cpt-insightspec-v3-fr-create-alerts`

The system **MUST** let an alert be created in realtime.

**Actors**: `cpt-insightspec-v3-actor-dashboard-author`

### 5.9 Query Optimization

TBD

### 5.10 Data Access

#### Read Data Over the API

- [ ] `p1` - **ID**: `cpt-insightspec-v3-fr-read-data`

The system **MUST** let stored data be read out over the API.

**Actors**: `cpt-insightspec-v3-actor-dashboard-author`

#### Download Data as a Report

- [ ] `p2` - **ID**: `cpt-insightspec-v3-fr-download-report`

The system **MUST** let data be downloaded manually, in a report.

**Actors**: `cpt-insightspec-v3-actor-dashboard-author`

## 6. Non-Functional Requirements

### 6.1 NFR Inclusions

One requirement per quality vector, in the priority order the vectors carry.

#### Efficiency

- [ ] `p1` - **ID**: `cpt-insightspec-v3-nfr-efficiency`

The system **MUST** run within the deployment footprint already recommended for Insight, without raising it.

**Threshold**: CPU, RAM and disk per environment no higher than the previous release, measured against the reference organization.

#### Reliability

- [ ] `p1` - **ID**: `cpt-insightspec-v3-nfr-reliability`

The system **MUST** stay available for ingest and read.

**Threshold**: at least 99.9% uptime per service.

#### Performance

- [ ] `p1` - **ID**: `cpt-insightspec-v3-nfr-performance`

Dashboards **MUST** open quickly at reference-organization scale.

**Threshold**: dashboard open p95 under 2 s; first paint p95 (LCP) at most 2,500 ms.

#### Security

- [ ] `p1` - **ID**: `cpt-insightspec-v3-nfr-security`

Published artifacts **MUST** carry no critical findings.

**Threshold**: zero critical findings across dependency, code, secret and image scans. Each scan enforces this threshold at a different point:

- Secret scan: `secrets (diff)` runs on a pull request to `main` and is a required check there. A finding blocks the merge. A pull request to a `release-**` branch gets no secret scan.
- Dependency and code scans: on a pull request to `main`, `security scan` fails on a fixable critical Trivy finding or on a Semgrep finding that the pull request adds. The ruleset does not require this check, and the merge queue does not run it. A red `security scan` does not block the merge. A pull request to a `release-**` branch gets no dependency or code scan.
- Image scan: the image build fails on a fixable critical finding, in the merge queue and on a pull request to a `release-**` branch. This check is not required. On `main` and on `release-**` branches, the same scan stops the publish: the image gets no tag. Two images have no scan before the publish. A nightly scan of `insight-seed:latest` fails on a fixable critical finding. `insight-ui-tests` has no image scan.

#### Versatility

- [ ] `p1` - **ID**: `cpt-insightspec-v3-nfr-versatility`

Adding data, a widget type, a dashboard or an alert **MUST NOT** require changes to service or renderer code.

**Threshold**: a new data source lands through the ingest contract alone; a new widget type ships as a schema change alone; a new dashboard and a new alert are created through the product, with no code change.


### 6.2 NFR Exclusions

None. Every project-default NFR applies.


## 7. Public Library Interfaces

### 7.1 Public API Surface

TBD

### 7.2 External Integration Contracts

TBD

## 8. Use Cases

#### TBD

- [ ] `p2` - **ID**: `cpt-insightspec-v3-usecase-tbd`

**Actor**: `cpt-insightspec-v3-actor-dashboard-author`

**Preconditions**:
- TBD

**Main Flow**:
1. TBD

**Postconditions**:
- TBD

## 9. Acceptance Criteria

The three Constructor Fabric quality gates are below. CI runs the tests and checks the coverage on each pull request and in the merge queue. `Coverage gate` checks the coverage, and `CI gate` fails when a test, lint or coverage job fails. The ruleset does not require these checks, so a failure does not block the merge.

- [ ] Tests and metrics exist and pass for every one of the five quality vectors
- [ ] New-code line coverage above 80%, and no change lowers a component's coverage
- [ ] Metrics collected and compared release to release: a metric either improves or does not degrade, and any degradation carries a documented, owned waiver

## 10. Dependencies

TBD

## 11. Assumptions

TBD

## 12. Risks
