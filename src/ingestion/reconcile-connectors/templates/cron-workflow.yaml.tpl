# Argo CronWorkflow rendered per connector by lib/argo.sh:argo_apply_cronworkflow.
# Variables (consumed by python/render_cronworkflow.py via string.Template /
# envsubst):
#   ${CONNECTOR}            — connector slug (e.g. "github", "ms-entra")
#   ${CONNECTION_NAME}      — Airbyte connection name; pattern
#                              {connector}-{source_id}-{tenant}-conn
#   ${SCHEDULES}            — YAML flow array of cron strings, one per
#                              schedule; precedence resolved by caller
#                              (API > Secret annotation > descriptor.schedule > default)
#   ${TENANT}               — tenant slug
#   ${CRON_NAME}            — object name, from lib/argo.sh:argo_cron_workflow_name
#                              (Argo caps a CronWorkflow name at 52 characters)
#   ${INSIGHT_SOURCE_ID}    — secret annotation insight.cyberfabric.com/source-id
#   ${DATA_SOURCE}          — connector slug; jira selects its two-step dbt path
#   ${DBT_SELECT}           — descriptor.dbt_select, e.g. `tag:ms-entra+`
#   ${DBT_SELECT_STAGING}   — only set for jira (data_source==jira); empty
#                              otherwise — the pipeline guards on data_source
#   ${INSIGHT_NAMESPACE}    — defaults to "insight" (resolved by env.sh / Helm)
#   ${ARGO_INSTANCE_ID}     — required: must match the Argo controller's
#                              `instanceID:` config, otherwise the controller
#                              ignores the workflow.
#   ${ARGO_SERVICE_ACCOUNT} — SA the workflow pods run under (chart provides
#                              {release}-reconcile)
#
# We submit `ingestion-pipeline` (not bare `airbyte-sync`) so the chained
# DAG fires sync → dbt-run. Otherwise
# Bronze rows would land but Silver / class_* tables would never get
# rebuilt, leaving downstream consumers on stale data.
apiVersion: argoproj.io/v1alpha1
kind: CronWorkflow
metadata:
  name: ${CRON_NAME}
  namespace: ${INSIGHT_NAMESPACE}
  annotations:
    insight.cyberfabric.com/schedule-origin: ${SCHEDULE_ORIGIN}
    insight.cyberfabric.com/deployment-schedule: ${DEPLOYMENT_SCHEDULE}
  labels:
    app.kubernetes.io/name: insight-reconcile
    app.kubernetes.io/component: connector-sync
    insight.cyberfabric.com/connector: ${CONNECTOR}
    insight.cyberfabric.com/tenant: ${TENANT}
    insight.cyberfabric.com/source-id: "${INSIGHT_SOURCE_ID}"
    workflows.argoproj.io/controller-instanceid: ${ARGO_INSTANCE_ID}
spec:
  # `schedules:` (array) is the Argo Workflows >=3.5 schema. The legacy
  # singular `schedule:` is rejected by the new CRD with a strict-decoding
  # `unknown field "spec.schedule"` error (same fix as the chart's
  # reconcile-cron.yaml, PR #549).
  schedules: ${SCHEDULES}
  timezone: UTC
  concurrencyPolicy: Forbid
  startingDeadlineSeconds: 300
  workflowMetadata:
    labels:
      insight.cyberfabric.com/sync-instance: ${CRON_NAME}
  workflowSpec:
    serviceAccountName: ${ARGO_SERVICE_ACCOUNT}
    workflowTemplateRef:
      name: ingestion-pipeline
    arguments:
      parameters:
        - name: sync_dedup
          value: "true"
        - name: connection_name
          value: "${CONNECTION_NAME}"
        - name: insight_source_id
          value: "${INSIGHT_SOURCE_ID}"
        - name: data_source
          value: "${DATA_SOURCE}"
        - name: dbt_select
          value: "${DBT_SELECT}"
        - name: dbt_select_staging
          value: "${DBT_SELECT_STAGING}"
