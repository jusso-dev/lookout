{{/*
Expand the name of the chart.
*/}}
{{- define "lookout.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" }}
{{- end }}

{{/*
Create a default fully qualified app name.
We truncate at 63 chars because some Kubernetes name fields are limited to this (by the DNS naming spec).
If release name contains chart name it will be used as a full name.
*/}}
{{- define "lookout.fullname" -}}
{{- if .Values.fullnameOverride }}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- $name := default .Chart.Name .Values.nameOverride }}
{{- if contains $name .Release.Name }}
{{- .Release.Name | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- printf "%s-%s" .Release.Name $name | trunc 63 | trimSuffix "-" }}
{{- end }}
{{- end }}
{{- end }}

{{/*
Create chart name and version as used by the chart label.
*/}}
{{- define "lookout.chart" -}}
{{- printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" | trunc 63 | trimSuffix "-" }}
{{- end }}

{{/*
Common labels.
*/}}
{{- define "lookout.labels" -}}
helm.sh/chart: {{ include "lookout.chart" . }}
{{ include "lookout.selectorLabels" . }}
{{- if .Chart.AppVersion }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
{{- end }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- with .Values.commonLabels }}
{{ toYaml . }}
{{- end }}
{{- end }}

{{/*
Selector labels.
*/}}
{{- define "lookout.selectorLabels" -}}
app.kubernetes.io/name: {{ include "lookout.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end }}

{{/*
Component labels (expects dict "root" . "component" "api").
*/}}
{{- define "lookout.componentLabels" -}}
{{ include "lookout.labels" .root }}
app.kubernetes.io/component: {{ .component }}
{{- end }}

{{/*
Component selector labels (expects dict "root" . "component" "api").
*/}}
{{- define "lookout.componentSelectorLabels" -}}
{{ include "lookout.selectorLabels" .root }}
app.kubernetes.io/component: {{ .component }}
{{- end }}

{{/*
ServiceAccount name.
*/}}
{{- define "lookout.serviceAccountName" -}}
{{- if .Values.serviceAccount.create }}
{{- default (include "lookout.fullname" .) .Values.serviceAccount.name }}
{{- else }}
{{- default "default" .Values.serviceAccount.name }}
{{- end }}
{{- end }}

{{/*
Backend container image reference.
*/}}
{{- define "lookout.backendImage" -}}
{{- $repo := .Values.image.backend.repository -}}
{{- if .Values.image.backend.digest -}}
{{- printf "%s@%s" $repo .Values.image.backend.digest -}}
{{- else -}}
{{- $tag := .Values.image.backend.tag | default .Values.image.tag | default .Chart.AppVersion -}}
{{- printf "%s:%s" $repo $tag -}}
{{- end -}}
{{- end }}

{{/*
Web container image reference.
*/}}
{{- define "lookout.webImage" -}}
{{- $repo := .Values.image.web.repository -}}
{{- if .Values.image.web.digest -}}
{{- printf "%s@%s" $repo .Values.image.web.digest -}}
{{- else -}}
{{- $tag := .Values.image.web.tag | default .Values.image.tag | default .Chart.AppVersion -}}
{{- printf "%s:%s" $repo $tag -}}
{{- end -}}
{{- end }}

{{/*
Optional browser sidecar container image reference.
*/}}
{{- define "lookout.browserImage" -}}
{{- $repo := .Values.browser.image.repository -}}
{{- if .Values.browser.image.digest -}}
{{- printf "%s@%s" $repo .Values.browser.image.digest -}}
{{- else -}}
{{- $tag := .Values.browser.image.tag | default .Values.image.tag | default .Chart.AppVersion -}}
{{- printf "%s:%s" $repo $tag -}}
{{- end -}}
{{- end }}

{{/*
Dev-only Postgres container image reference.
*/}}
{{- define "lookout.postgresImage" -}}
{{- $repo := .Values.postgresql.image.repository -}}
{{- if .Values.postgresql.image.digest -}}
{{- printf "%s:%s@%s" $repo .Values.postgresql.image.tag .Values.postgresql.image.digest -}}
{{- else -}}
{{- printf "%s:%s" $repo .Values.postgresql.image.tag -}}
{{- end -}}
{{- end }}

{{/*
Resolve the Secret name and key for DATABASE_URL.
No default secret value is ever created or embedded.
*/}}
{{- define "lookout.postgresSecretName" -}}
{{- if .Values.postgresql.enabled -}}
{{- .Values.postgresql.auth.existingSecret | default .Values.postgres.existingSecret | default .Values.secrets.existingSecret | default (printf "%s-postgres" (include "lookout.fullname" .)) -}}
{{- else -}}
{{- .Values.postgres.existingSecret | default .Values.secrets.existingSecret | default (printf "%s-postgres" (include "lookout.fullname" .)) -}}
{{- end -}}
{{- end }}

{{- define "lookout.postgresSecretKey" -}}
{{- if .Values.postgresql.enabled -}}
{{- .Values.postgresql.auth.databaseUrlKey | default "database-url" -}}
{{- else -}}
{{- .Values.postgres.existingSecretKey | default "database-url" -}}
{{- end -}}
{{- end }}

{{/*
Backend secret environment variables rendered exclusively from Kubernetes Secrets.
*/}}
{{- define "lookout.backendSecretEnv" -}}
- name: DATABASE_URL
  valueFrom:
    secretKeyRef:
      name: {{ include "lookout.postgresSecretName" . }}
      key: {{ include "lookout.postgresSecretKey" . }}
      optional: false
{{- $secretKeySecret := .Values.secrets.secretKey.existingSecret | default .Values.secrets.existingSecret }}
{{- if $secretKeySecret }}
- name: LOOKOUT_SECRET_KEY
  valueFrom:
    secretKeyRef:
      name: {{ $secretKeySecret }}
      key: {{ .Values.secrets.secretKey.key | default "secret-key" }}
      optional: {{ ne .Values.config.env "production" }}
{{- end }}
{{- if .Values.secrets.secretKeyPrevious.existingSecret }}
- name: LOOKOUT_SECRET_KEY_PREVIOUS
  valueFrom:
    secretKeyRef:
      name: {{ .Values.secrets.secretKeyPrevious.existingSecret }}
      key: {{ .Values.secrets.secretKeyPrevious.key | default "secret-key-previous" }}
      optional: true
{{- end }}
{{- if .Values.secrets.smtp.existingSecret }}
- name: LOOKOUT_SMTP_URL
  valueFrom:
    secretKeyRef:
      name: {{ .Values.secrets.smtp.existingSecret }}
      key: {{ .Values.secrets.smtp.key | default "smtp-url" }}
      optional: false
{{- end }}
{{- if .Values.secrets.ai.existingSecret }}
- name: LOOKOUT_AI_API_KEY
  valueFrom:
    secretKeyRef:
      name: {{ .Values.secrets.ai.existingSecret }}
      key: {{ .Values.secrets.ai.key | default "ai-api-key" }}
      optional: false
{{- end }}
{{- if and .Values.metrics.enabled .Values.secrets.metrics.existingSecret }}
- name: LOOKOUT_METRICS_TOKEN
  valueFrom:
    secretKeyRef:
      name: {{ .Values.secrets.metrics.existingSecret }}
      key: {{ .Values.secrets.metrics.key | default "metrics-token" }}
      optional: false
{{- end }}
{{- end }}

{{/*
Reusable DNS egress rule for NetworkPolicies.
*/}}
{{- define "lookout.dnsEgressRule" -}}
- to:
    - namespaceSelector:
        {{- toYaml .Values.networkPolicy.dns.namespaceSelector | nindent 8 }}
      {{- if .Values.networkPolicy.dns.podSelector }}
      podSelector:
        {{- toYaml .Values.networkPolicy.dns.podSelector | nindent 8 }}
      {{- end }}
  ports:
    - protocol: UDP
      port: {{ .Values.networkPolicy.dns.port }}
    - protocol: TCP
      port: {{ .Values.networkPolicy.dns.port }}
{{- end }}

{{/*
Reusable Postgres egress rules for NetworkPolicies (api, worker, migration).
*/}}
{{- define "lookout.postgresEgressRules" -}}
{{- if .Values.postgresql.enabled }}
- to:
    - podSelector:
        matchLabels:
          {{- include "lookout.componentSelectorLabels" (dict "root" . "component" "postgres") | nindent 10 }}
  ports:
    - protocol: TCP
      port: {{ .Values.postgres.port }}
{{- end }}
{{- if or .Values.networkPolicy.postgres.namespaceSelector .Values.networkPolicy.postgres.podSelector }}
- to:
    - {{- if .Values.networkPolicy.postgres.namespaceSelector }}
      namespaceSelector:
        {{- toYaml .Values.networkPolicy.postgres.namespaceSelector | nindent 8 }}
      {{- end }}
      {{- if .Values.networkPolicy.postgres.podSelector }}
      podSelector:
        {{- toYaml .Values.networkPolicy.postgres.podSelector | nindent 8 }}
      {{- end }}
  ports:
    - protocol: TCP
      port: {{ .Values.postgres.port }}
{{- end }}
{{- range .Values.networkPolicy.postgres.cidrs }}
- to:
    - ipBlock:
        cidr: {{ . }}
  ports:
    - protocol: TCP
      port: {{ $.Values.postgres.port }}
{{- end }}
{{- end }}

{{/*
Migration hook lifecycle: use post-install when dev Postgres is deployed by this
chart so the database pod exists before migration runs; use pre-install for external Postgres.
*/}}
{{- define "lookout.migrationHook" -}}
{{- if and .Values.postgresql.enabled (eq .Values.migration.hook "pre-install,pre-upgrade") -}}
post-install,pre-upgrade
{{- else -}}
{{ .Values.migration.hook }}
{{- end -}}
{{- end }}
