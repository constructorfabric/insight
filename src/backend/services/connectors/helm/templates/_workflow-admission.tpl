{{- define "insight-connectors.workflowAdmission" -}}
{{- $account := include "insight-connectors.fullname" . }}
{{- $name := printf "%s-workflows.%s" $account .Release.Namespace }}
{{- $quantity := `("cpu":"[0-9]+m"(,"memory":"[0-9]+")?|"memory":"[0-9]+")` }}
{{- $resources := printf `,"resources":\{"limits":\{%s\},"requests":\{%s\}\}` $quantity $quantity }}
{{- $memoryEnv := `"env":\[\{"name":"DBT_QUERY_MEMORY_BYTES","value":"[0-9]+"\}\],` }}
apiVersion: admissionregistration.k8s.io/v1
kind: ValidatingAdmissionPolicy
metadata:
  name: {{ $name }}
spec:
  failurePolicy: Fail
  matchConstraints:
    resourceRules:
      - apiGroups: [argoproj.io]
        apiVersions: [v1alpha1]
        operations: [CREATE, UPDATE, DELETE]
        resources: [workflows]
  matchConditions:
    - name: connectors-service-account
      expression: >-
        request.namespace == {{ .Release.Namespace | quote }} &&
        request.userInfo.username == {{ printf "system:serviceaccount:%s:%s" .Release.Namespace $account | quote }}
  variables:
    - name: parameters
      expression: object.spec.arguments.parameters
    - name: template
      expression: 'object.spec.?workflowTemplateRef.orValue({})'
    - name: stopFields
      expression: '["shutdown", "suspend", "activeDeadlineSeconds"]'
    - name: stopAnnotations
      expression: '["insight.cyberfabric.com/sync-cancel", "insight.cyberfabric.com/wait-timeout"]'
    - name: before
      expression: 'oldObject.metadata.?annotations.orValue({})'
    - name: after
      expression: 'object.metadata.?annotations.orValue({})'
  validations:
    - expression: >-
        request.operation != 'CREATE' || variables.template == {'name': 'reconcile-instance'} ||
        (object.spec.all(field, field in ['workflowTemplateRef', 'serviceAccountName', 'ttlStrategy', 'arguments']) &&
         object.spec.workflowTemplateRef == {'name': 'ingestion-pipeline'} &&
         object.spec.serviceAccountName == {{ required "cluster.workflowServiceAccount is required" .Values.cluster.workflowServiceAccount | quote }} &&
         object.spec.ttlStrategy == {'secondsAfterCompletion': 86400} &&
         object.spec.arguments == {'parameters': variables.parameters} &&
         object.?status.orValue({}) == {})
      message: Connectors may create only the approved ingestion Workflow and service account, without spec or status overrides.
    - expression: >-
        request.operation != 'CREATE' || variables.template == {'name': 'reconcile-instance'} ||
        (size(variables.parameters) <= 10 && variables.parameters.all(p,
          p == {'name': p.name, 'value': p.value} &&
          variables.parameters.exists_one(candidate, candidate.name == p.name) &&
          (p.name in ['connection_name', 'data_source', 'insight_source_id'] ? p.value.matches('^[a-z0-9-]+$') :
           p.name in ['dbt_select', 'dbt_select_staging'] ? p.value.matches('^[a-zA-Z0-9_ :,+.*-]*$') :
           p.name == 'sync_dedup' ? p.value == 'true' :
           p.name == 'dbt_full_refresh' ? p.value == 'false' :
           p.name == 'sync_resources' ? p.value.matches(r'^\{("[a-z_]+":[0-9]+(,"[a-z_]+":[0-9]+)*)?\}$') :
           p.name == 'dbt_pod_patch' ? p.value.matches(r'{{ printf `^(\{\}|\{"containers":\[\{(%s)?"name":"main"(%s)?\}\]\})$` $memoryEnv $resources }}') :
           p.name == 'identity_pod_patch' && p.value.matches(r'{{ printf `^(\{\}|\{"containers":\[\{"name":"main"%s\}\]\})$` $resources }}'))
        ))
      message: Connectors may supply only approved ingestion parameters and resource settings.
    - expression: >-
        request.operation != 'CREATE' || variables.template != {'name': 'reconcile-instance'} ||
        (object.spec.all(field, field in ['workflowTemplateRef', 'serviceAccountName', 'ttlStrategy', 'arguments']) &&
         object.spec.serviceAccountName == {{ required "cluster.workflowServiceAccount is required" .Values.cluster.workflowServiceAccount | quote }} &&
         object.spec.ttlStrategy == {'secondsAfterCompletion': 86400} &&
         object.spec.arguments == {'parameters': variables.parameters} &&
         object.?status.orValue({}) == {} &&
         size(variables.parameters) == 3 && variables.parameters.all(p,
          p == {'name': p.name, 'value': p.value} &&
          variables.parameters.exists_one(candidate, candidate.name == p.name) &&
          (p.name == 'tenant' ? p.value.matches('^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$') :
           p.name in ['connector', 'source_id'] && p.value.matches('^[a-z0-9][a-z0-9-]*$'))))
      message: Connectors may create a reconcile run only for one instance, with the reconcile account and no overrides.
    - expression: >-
        request.operation != 'UPDATE' ||
        (object.spec.all(field, field in variables.stopFields || object.spec[?field] == oldObject.spec[?field]) &&
         oldObject.spec.all(field, field in variables.stopFields || object.spec[?field] == oldObject.spec[?field]) &&
         (object.spec.?shutdown == oldObject.spec.?shutdown || object.spec.?shutdown.orValue('') == 'Terminate') &&
         (object.spec.?activeDeadlineSeconds == oldObject.spec.?activeDeadlineSeconds || object.spec.?activeDeadlineSeconds.orValue(-1) == 0) &&
         object.?status == oldObject.?status &&
         object.metadata.?labels == oldObject.metadata.?labels &&
         object.metadata.?ownerReferences == oldObject.metadata.?ownerReferences &&
         object.metadata.?finalizers == oldObject.metadata.?finalizers &&
         variables.before.all(key, key in variables.stopAnnotations || variables.before[?key] == variables.after[?key]) &&
         variables.after.all(key, key in variables.stopAnnotations || variables.before[?key] == variables.after[?key]))
      message: Connectors may update only Workflow suspension, termination and their stop markers.
    - expression: >-
        request.operation != 'DELETE' ||
        oldObject.spec.?workflowTemplateRef.orValue({}) == {'name': 'reconcile-instance'}
      message: Connectors may delete only reconcile runs.
---
apiVersion: admissionregistration.k8s.io/v1
kind: ValidatingAdmissionPolicyBinding
metadata:
  name: {{ $name }}
spec:
  policyName: {{ $name }}
  validationActions: [Deny]
{{- end }}
