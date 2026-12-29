# Configuring Insight Connectors

Connectors pull data from your tools — Jira issues, Slack messages, GitHub pull requests, and so on — into ClickHouse Bronze via Airbyte. Each connector is a single Kubernetes Secret; the reconcile loop discovers it automatically and provisions the matching Airbyte source and connection, no further steps required.

## Prerequisites

- A completed Insight install per the deployment runbook: [HELM_DEPLOY.md](./HELM_DEPLOY.md).
- The `insight-reconcile-loop` CronWorkflow present in the `insight` namespace (installed as part of that runbook).
- Airbyte reachable and `airbyte.namespace` set per Step 1 of the runbook. The reconcile loop reads Airbyte's `airbyte-auth-secrets` from Airbyte's own namespace at run time (the chart renders the Role/RoleBinding for it) — do **not** copy that Secret into `insight`.

## Contents

<!-- toc -->

- [Prerequisites](#prerequisites)
- [Contents](#contents)
- [Anatomy of a connector Secret](#anatomy-of-a-connector-secret)
- [When a connector syncs](#when-a-connector-syncs)
- [The available connectors](#the-available-connectors)
- [Example Secret for every connector](#example-secret-for-every-connector)
  - [AI & coding assistants](#ai--coding-assistants)
  - [Source control & CI](#source-control--ci)
  - [Issue tracking & docs](#issue-tracking--docs)
  - [Communication & meetings](#communication--meetings)
  - [HR & identity](#hr--identity)
  - [CRM & support](#crm--support)
  - [Quality & testing](#quality--testing)
- [Troubleshooting](#troubleshooting)

<!-- /toc -->

## Anatomy of a connector Secret

Every connector Secret needs these things for the reconcile loop to discover and wire it up:

- **A label**, `app.kubernetes.io/part-of: insight` — the selector the reconcile loop uses to find connector Secrets.
- **The tenant label**, `insight.cyberfabric.com/tenant: <tenant UUID>` — the tenant that owns the data of the source, in lowercase with hyphens. Only a Secret in the app namespace can omit it: such a Secret belongs to the install tenant (`authenticator.oidc.defaultTenantId`). Reconcile does not apply another Secret without a valid tenant label.
- **Two annotations**: `insight.cyberfabric.com/connector: <name>` identifies which connector definition to use, and `insight.cyberfabric.com/source-id: <id>` names this specific source instance (the convention is `<name>-main`). Two connectors that describe accounts of the SAME vendor instance must share one source id — an account is keyed on (source type, source id, account id), so a different id makes one account into two. `github` and `github-directory` are such a pair: both use the source id of the `github` Secret.
- **`stringData`** holding the connector's required fields — credentials, base URLs, and similar settings specific to that tool.

Reconcile reads connector Secrets from two namespaces: the app namespace (`insight`) and `<namespace>-connector-secrets` (`insight-connector-secrets`). The examples in this document are in the app namespace and have no tenant label, so they belong to the install tenant. For a tenant other than the install tenant, add the tenant label. See [the tenant runbook](../docs/operations/MULTI-TENANT-INSTALL.md#add-a-connector-for-a-tenant).

For example, the Jira connector Secret (`connectors/jira.yaml`) looks like this:

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-jira-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: jira, insight.cyberfabric.com/source-id: jira-main }
type: Opaque
stringData:
  jira_instance_url: "https://your-org.atlassian.net"
  jira_email:        "svc@your-org.com"
  jira_api_token:    "ATATT-CHANGE_ME"
```

## When a connector syncs

Each connector instance syncs on its own CronWorkflow, in UTC. Its schedule comes from the first of these that sets one:

1. a schedule an admin saved for the instance on the Connector health page;
2. the Secret annotation `insight.cyberfabric.com/schedule`: one cron expression, or several on separate lines;
3. the `schedule` in the connector's `descriptor.yaml`;
4. `0 0 * * *`, midnight UTC.

The instance is the pair of the Secret's `connector` and `source-id` annotations; the Secret's own name plays no part. An admin's saved schedule belongs to that pair, so changing `source-id` makes a new instance with no saved schedule. Resetting the schedule on the page returns the instance to the annotation, the descriptor or the default, in that order. The connectors service applies a saved schedule immediately when the CronWorkflow carries its deployment schedule; otherwise it waits for the next reconcile pass. Reconcile runs with `ingestion.templates.enabled: true`, reads the saved schedules from the service's database and preserves them on later passes. Each rendered CronWorkflow records the annotation, descriptor or default fallback in `insight.cyberfabric.com/deployment-schedule`, so clearing a saved request restores that schedule.

```yaml
metadata:
  annotations:
    insight.cyberfabric.com/connector: jira
    insight.cyberfabric.com/source-id: jira-main
    insight.cyberfabric.com/schedule: "0 */4 * * *"
```

## The available connectors

The canonical list is the descriptors in `src/ingestion/connectors/*/*/descriptor.yaml`; this document carries example Secrets for the common ones. Replace `CHANGE_ME` (and any other placeholder) values in whichever connector files you need, under `connectors/`:

`jira`, `slack`, `github`, `gitlab`, `m365`, `zoom`, `confluence`, `zendesk`, `bamboohr`, `ms-entra`, `outline`, `hubspot`, `cursor`, `chatgpt-team`, `claude-team`, `claude-enterprise`, `bitbucket-cloud`, `zulip-proxy`, `allure`.

Apply all of them at once, or one at a time:

```sh
kubectl -n insight apply -f connectors/      # all connectors at once
# or one at a time:
kubectl -n insight apply -f connectors/jira.yaml
```

You only need to create Secrets for the tools you actually use — an unused connector file can be left unfilled and simply not applied.

The reconcile loop scans the `insight` and `insight-connector-secrets` namespaces about every 15 minutes. On a new or changed connector Secret, it provisions the matching Airbyte source and connection and starts syncing into Bronze automatically — no further steps once the Secret is applied and filled in correctly.

## Example Secret for every connector

Each block below is a complete, copy-paste-ready Secret for one connector. Fill in the `CHANGE_ME` (and any other placeholder) values, save it under `connectors/<name>.yaml`, and apply it as shown above.

One thing to know before you copy these:

- Connectors marked ⚠ are CDK connectors (built on Airbyte's Connector Development Kit). They bake their own `url_base` into the connector image, so they cannot be repointed at a mock or self-hosted endpoint.

### AI & coding assistants

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-chatgpt-team-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: chatgpt-team, insight.cyberfabric.com/source-id: chatgpt-team-main }
type: Opaque
stringData:
  chatgpt_account_id: "CHANGE_ME"
  proxy_url:          "CHANGE_ME"        # your ChatGPT admin-proxy base URL
  proxy_auth_token:   "CHANGE_ME"
  # chatgpt_org_id:   "CHANGE_ME"        # optional (subscription streams)
  # start_date:       "2026-01-01"       # optional
```

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-claude-team-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: claude-team, insight.cyberfabric.com/source-id: claude-team-main }
type: Opaque
stringData:
  claude_org_id:    "CHANGE_ME"
  proxy_url:        "CHANGE_ME"
  proxy_auth_token: "CHANGE_ME"
```

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-claude-enterprise-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: claude-enterprise, insight.cyberfabric.com/source-id: claude-enterprise-main }
type: Opaque
stringData:
  analytics_api_key: "CHANGE_ME"
```

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-cursor-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: cursor, insight.cyberfabric.com/source-id: cursor-main }
type: Opaque
stringData:
  cursor_api_key: "CHANGE_ME"
```

### Source control & CI

```yaml
# Declarative GitLab connector on the git-cli-proxy: commit-level data comes
# from a bare clone served by the proxy instead of one vendor API call per
# commit. Needs a deployed git-cli-proxy (gitCliProxy.deploy); its address and
# token are injected by reconcile, so this Secret carries neither.
apiVersion: v1
kind: Secret
metadata:
  name: insight-gitlab-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: gitlab, insight.cyberfabric.com/source-id: gitlab-main }
type: Opaque
stringData:
  gitlab_url:        "https://gitlab.example.com"
  gitlab_token:      "CHANGE_ME"
  gitlab_groups:     '["acme"]'
  gitlab_start_date: "2026-01-01"
```

```yaml
# Declarative Bitbucket Cloud connector on the git-cli-proxy: commit-level data
# comes from a bare clone served by the proxy instead of one vendor API call per
# commit. Needs a deployed git-cli-proxy (gitCliProxy.deploy); its address and
# token are injected by reconcile, so this Secret carries neither.
apiVersion: v1
kind: Secret
metadata:
  name: insight-bitbucket-cloud-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: bitbucket-cloud, insight.cyberfabric.com/source-id: bitbucket-cloud-main }
type: Opaque
stringData:
  bitbucket_token:      "CHANGE_ME"    # workspace access token, or an App Password with bitbucket_username
  bitbucket_username:   ""             # required only for an App Password / personal API token
  bitbucket_workspaces: '["acme"]'     # JSON array of workspace slugs
  bitbucket_start_date: "2026-01-01"
```

```yaml
# Declarative GitHub connector on the git-cli-proxy: commit-level data comes
# from a bare clone served by the proxy instead of one vendor API call per
# commit. Needs a deployed git-cli-proxy (gitCliProxy.deploy); its address and
# token are injected by reconcile, so this Secret carries neither.
apiVersion: v1
kind: Secret
metadata:
  name: insight-github-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: github, insight.cyberfabric.com/source-id: github-main }
type: Opaque
stringData:
  github_token:         "ghp_CHANGE_ME"   # repo, read:org, read:project, user:email
  github_organizations: '["myorg"]'       # JSON array
  github_start_date:    "2026-01-01"
```

The `github` Secret also runs the `github-directory` connector (organization members, hourly). It needs no Secret of its own. Sign-in through GitHub needs this connector: without the member rows, a GitHub login resolves to no person and the callback returns 403.

Before the upgrade, give the token of each `github` Secret the `user:email` permission (or `read:user`). Without it, the connection check of `github-directory` fails, and reconcile suspends the syncs of `github` too.

The upgrade does not change the instance of a separate `github-directory` Secret. The instance keeps its token, organizations and schedule:

- **The separate Secret has the source id of the `github` Secret.** Reconcile logs a WARN that names both Secrets. While the separate Secret exists, a change of the GitHub token in the portal does not reach `github-directory`, and removal of the `github` connector does not stop it. The removal dialog in the portal still names GitHub Directory. Its syncs continue, and its data stays visible, until you delete the separate Secret.
- **The separate Secret has a different source id.** The `github` Secret also gives an instance, so the member list loads two times until you delete the separate Secret. When you delete the separate Secret, reconcile removes its instance and hides its data. First make sure that the `github-directory` instance of the `github` Secret has a finished sync.

Do not delete the separate Secret before the upgrade. Reconcile then removes its instance, and hides the member data until the upgrade creates the bundled instance.

Do not delete the separate Secret before the token of the `github` Secret has the `user:email` permission. The connection check then fails, and reconcile suspends the syncs of `github` and `github-directory` until the check passes.

To run `github-directory` only on the `github` Secret, do these steps after the upgrade:

1. Give the token of the `github` Secret the `user:email` permission. Make sure that its organizations include those of the separate Secret.
2. Delete the separate Secret.

When both Secrets have the same source id, the next reconcile moves the instance to the `github` Secret. It checks the connection, starts one sync and applies the schedule of the connector.

### Issue tracking & docs

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-jira-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: jira, insight.cyberfabric.com/source-id: jira-main }
type: Opaque
stringData:
  jira_instance_url: "https://your-org.atlassian.net"
  jira_email:        "svc@your-org.com"
  jira_api_token:    "ATATT-CHANGE_ME"
```

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-confluence-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: confluence, insight.cyberfabric.com/source-id: confluence-main }
type: Opaque
stringData:
  confluence_instance_url: "https://your-org.atlassian.net/wiki"
  confluence_email:        "svc@your-org.com"
  confluence_api_token:    "ATATT-CHANGE_ME"
  confluence_start_date:   "2026-01-01"
```

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-outline-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: outline, insight.cyberfabric.com/source-id: outline-main }
type: Opaque
stringData:
  outline_instance_url: "https://your-outline-host"
  outline_api_token:    "CHANGE_ME"
  outline_start_date:   "2026-01-01"
```

### Communication & meetings

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-slack-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: slack, insight.cyberfabric.com/source-id: slack-main }
type: Opaque
stringData:
  slack_user_token: "xoxp-CHANGE_ME"   # user token, not a bot token (xoxb-)
  slack_start_date: "2026-01-01"
```

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-zoom-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: zoom, insight.cyberfabric.com/source-id: zoom-main }
type: Opaque
stringData:
  zoom_account_id:   "CHANGE_ME"
  zoom_client_id:    "CHANGE_ME"
  zoom_client_secret: "CHANGE_ME"
```

The `zoom` Secret also runs the `zoom-joined` connector (external meetings, hourly). It needs no Secret of its own.

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-m365-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: m365, insight.cyberfabric.com/source-id: m365-main }
type: Opaque
stringData:
  azure_tenant_id:     "CHANGE_ME"
  azure_client_id:     "CHANGE_ME"
  azure_client_secret: "CHANGE_ME"
  # calendar_days:     "7"   # optional, read by outlook-calendar
```

The `m365` Secret also runs the `outlook-calendar` connector (Calendar Meeting Hours, daily). It needs no Secret of its own. It reads calendars only when the app holds `Calendars.ReadBasic.All`, `Calendars.Read` or `Calendars.ReadWrite`; without one, its sync reads nothing and succeeds.

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-zulip-proxy-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: zulip-proxy, insight.cyberfabric.com/source-id: zulip-proxy-main }
type: Opaque
stringData:
  zulip_proxy_base_url:   "CHANGE_ME"
  zulip_proxy_api_key:    "CHANGE_ME"
  zulip_proxy_start_date: "2026-01-01"
```

### HR & identity

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-bamboohr-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: bamboohr, insight.cyberfabric.com/source-id: bamboohr-main }
type: Opaque
stringData:
  bamboohr_api_key: "CHANGE_ME"
  bamboohr_domain:  "your-company"           # the <domain> in <domain>.bamboohr.com
```

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-ms-entra-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: ms-entra, insight.cyberfabric.com/source-id: ms-entra-main }
type: Opaque
stringData:
  azure_tenant_id:     "CHANGE_ME"
  azure_client_id:     "CHANGE_ME"
  azure_client_secret: "CHANGE_ME"
```

### CRM & support

```yaml
# ⚠ CDK connector; baked url_base (api.hubapi.com)
apiVersion: v1
kind: Secret
metadata:
  name: insight-hubspot-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: hubspot, insight.cyberfabric.com/source-id: hubspot-main }
type: Opaque
stringData:
  hubspot_access_token: "CHANGE_ME"
```

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-zendesk-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: zendesk, insight.cyberfabric.com/source-id: zendesk-main }
type: Opaque
stringData:
  zendesk_subdomain: "your-subdomain"        # <subdomain>.zendesk.com
  zendesk_client_id: "CHANGE_ME"             # confidential OAuth client, read scope
  zendesk_secret:    "CHANGE_ME"
  # zendesk_start_date: "2026-01-01"         # optional; empty reads the whole account
  # zendesk_jira_external_id: "CHANGE_ME"    # optional; only for the Jira integration V2
```

### Quality & testing

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: insight-allure-main
  namespace: insight
  labels: { app.kubernetes.io/part-of: insight }
  annotations: { insight.cyberfabric.com/connector: allure, insight.cyberfabric.com/source-id: allure-main }
type: Opaque
stringData:
  allure_url:         "https://allure.example.com"
  allure_api_token:   "CHANGE_ME"
  # allure_project_ids: '[7, 12]'
```

## Troubleshooting

| Problem | What to check |
|---------|-----------------|
| Connectors are not syncing | Confirm `airbyte.namespace` points at the namespace holding Airbyte's `airbyte-auth-secrets` and that the chart's Role/RoleBinding exists there (Step 1/3 of the deployment runbook, [HELM_DEPLOY.md](./HELM_DEPLOY.md)). The reconcile loop runs as an Argo `CronWorkflow` named `insight-reconcile-loop` — **not** the analytics pod — so inspect the Workflow pods it spawns: `kubectl -n insight get pods -l workflows.argoproj.io/cron-workflow=insight-reconcile-loop`, then `kubectl -n insight logs <pod>` (or `argo logs @latest -n insight` if the Argo CLI is available) |
