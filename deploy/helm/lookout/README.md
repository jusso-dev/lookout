# Lookout Helm Chart

Optional Kubernetes deployment chart for [Lookout](https://github.com/jusso-dev/lookout) (website change and defacement monitor). Docker Compose remains the primary supported path; this chart provides a hardened, production-ready Kubernetes deployment with external Postgres, restricted Pod Security Standards, NetworkPolicies, Ingress/TLS, Prometheus metrics, and worker autoscaling.

## Supported Kubernetes Versions

- Kubernetes `>= 1.30` (tested in CI against Kubernetes `1.36` and `1.37`, including a live `kind` cluster with Calico NetworkPolicy enforcement and `restricted` Pod Security Admission).
- Helm `>= 3.14` (OCI registry support).

## Architecture

| Component | Workload | Role |
| --- | --- | --- |
| `web` | Deployment + Service (`:8080`) | Unprivileged nginx serving the React SPA and proxying `/api/` and `/healthz` to `api`. Only component exposed by Ingress. |
| `api` | Deployment + Service (`:8080`, optional `:9090`) | `lookout serve` REST API, `/healthz` liveness, `/readyz` readiness, optional `/metrics`. |
| `worker` | Deployment (+ optional Service `:9090`) | `lookout worker` scheduler, page fetcher, diff engine, alert dispatcher, and retention pruner. Scales independently via `worker.replicas` or HPA. |
| `migrate` | Job (`pre-install,pre-upgrade` hook) | Runs `lookout migrate` once per install/upgrade with a Postgres advisory lock before pods roll out. |
| `browser` | Optional Deployment + Service (`:3000`) | Optional headless browser sidecar (Epic 8), disabled by default, strictly isolated via NetworkPolicy. |
| `postgres` | Optional dev-only StatefulSet + Service (`:5432`) | Single-replica dev-only Postgres (`postgresql.enabled: false` by default). Use an external managed or operator-backed Postgres in production. |

## Security Defaults

- **No secret defaults:** `values.yaml` contains zero passwords, keys, or tokens. Every secret is referenced from pre-existing Kubernetes Secrets via `secretKeyRef`.
- **Restricted Pod Security Standard:** All pods run with `runAsNonRoot: true`, UID/GID `10001`, `readOnlyRootFilesystem: true`, `allowPrivilegeEscalation: false`, `capabilities.drop: [ALL]`, `seccompProfile.type: RuntimeDefault`, and `automountServiceAccountToken: false`.
- **NetworkPolicies (opt-in via `networkPolicy.enabled: true`):** Deny-by-default for ingress and egress across all pods, with explicit allow rules:
  - `web` -> `api` (`:8080`) and DNS only.
  - `api` <- `web` (`:8080`) only; egress to DNS, Postgres, and public internet (for SSRF-guarded filter previews).
  - `worker` <- no ingress (except optional Prometheus scrapes on `:9090`); egress ONLY to DNS, Postgres, optional browser sidecar, and public internet (`0.0.0.0/0` excluding RFC1918 `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, cloud metadata `169.254.0.0/16`, CGNAT `100.64.0.0/10`, and loopback `127.0.0.0/8`). Workers cannot reach cluster-internal services or the API.
  - `migrate` -> DNS and Postgres only (least privilege, no SMTP/AI/metrics secrets mounted).
- **Never expose `/readyz` or `/metrics` publicly:** Ingress routes only to `web`, which never proxies `/readyz` or `/metrics`.

## Installing from GHCR (Signed OCI Artefact)

Release charts are published to `oci://ghcr.io/jusso-dev/charts/lookout` and signed with keyless [cosign](https://docs.sigstore.dev/cosign/overview/) and GitHub build provenance attestations.

### 1. Verify the chart signature and provenance

```bash
VERSION=0.1.0

cosign verify "ghcr.io/jusso-dev/charts/lookout:${VERSION}" \
  --certificate-identity-regexp '^https://github.com/jusso-dev/lookout/\.github/workflows/(chart-release|release)\.yml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com

gh attestation verify "oci://ghcr.io/jusso-dev/charts/lookout:${VERSION}" \
  --repo jusso-dev/lookout
```

### 2. Create namespace and Secrets

Label the namespace with `restricted` Pod Security Admission (recommended):

```bash
kubectl create namespace lookout
kubectl label namespace lookout \
  pod-security.kubernetes.io/enforce=restricted \
  pod-security.kubernetes.io/audit=restricted \
  pod-security.kubernetes.io/warn=restricted
```

Create the required Kubernetes Secrets (never put secret values in Helm values files):

```bash
# External Postgres connection URL (required)
kubectl --namespace lookout create secret generic lookout-postgres \
  --from-literal=database-url='postgres://lookout:<strong-password>@db.example.internal:5432/lookout?sslmode=require'

# Application encryption key (required when config.env=production)
kubectl --namespace lookout create secret generic lookout-secrets \
  --from-literal=secret-key="$(openssl rand -base64 32)"
```

Optional secrets (create only if using email alerts, AI analysis, or authenticated `/metrics` scraping):

```bash
kubectl --namespace lookout create secret generic lookout-optional \
  --from-literal=smtp-url='smtps://user:pass@smtp.example.com:465' \
  --from-literal=ai-api-key='<provider-api-key>' \
  --from-literal=metrics-token="$(openssl rand -hex 24)"
```

### 3. Install the chart

From the OCI registry:

```bash
helm install lookout oci://ghcr.io/jusso-dev/charts/lookout \
  --version "${VERSION}" \
  --namespace lookout \
  --values values.yaml \
  --wait
```

Or from a local checkout:

```bash
helm install lookout deploy/helm/lookout \
  --namespace lookout \
  --values deploy/helm/lookout/examples/values-production.yaml \
  --wait
```

Verify the deployment with Helm tests:

```bash
helm test lookout --namespace lookout
```

## Existing Secret References

| Secret Purpose | Env Var | Values Path | Default Key | Required |
| --- | --- | --- | --- | --- |
| Postgres URL | `DATABASE_URL` | `postgres.existingSecret` / `postgres.existingSecretKey` | `database-url` | Always |
| Encryption key | `LOOKOUT_SECRET_KEY` | `secrets.secretKey.existingSecret` / `key` | `secret-key` | When `config.env=production` |
| Key rotation (old key) | `LOOKOUT_SECRET_KEY_PREVIOUS` | `secrets.secretKeyPrevious.existingSecret` / `key` | `secret-key-previous` | During key rotation only |
| Email SMTP URL | `LOOKOUT_SMTP_URL` | `secrets.smtp.existingSecret` / `key` | `smtp-url` | Optional (`config.alerts.smtpFrom` required with it) |
| AI provider API key | `LOOKOUT_AI_API_KEY` | `secrets.ai.existingSecret` / `key` | `ai-api-key` | Optional |
| Prometheus metrics bearer token | `LOOKOUT_METRICS_TOKEN` | `secrets.metrics.existingSecret` / `key` | `metrics-token` | Optional (recommended if `metrics.enabled=true`) |

You can also set `secrets.existingSecret` to share a single Secret name across `DATABASE_URL` and `LOOKOUT_SECRET_KEY`.

## Ingress and TLS Example

See [`examples/values-ingress-tls.yaml`](examples/values-ingress-tls.yaml) for a full example using `ingress-nginx` and `cert-manager`.

When `ingress.sseFriendlyAnnotations: true` (the default), the chart adds annotations so Server-Sent Events (SSE) streams are not buffered or dropped early and watch imports up to 50 MiB succeed:

- `nginx.ingress.kubernetes.io/proxy-buffering: "off"`
- `nginx.ingress.kubernetes.io/proxy-read-timeout: "3600"`
- `nginx.ingress.kubernetes.io/proxy-send-timeout: "3600"`
- `nginx.ingress.kubernetes.io/proxy-body-size: "50m"`

Remember to set `config.publicUrl` to `https://<your-host>` (which enables the `Secure` session cookie flag automatically) and `config.trustedProxies` to the pod/service CIDR of your Ingress controller and `web` pods so per-IP rate limiting and sign-in lockouts work accurately.

## Worker Autoscaling & Prometheus Metrics

Enable Prometheus scraping and alert rules:

```yaml
metrics:
  enabled: true
  serviceMonitor:
    enabled: true
  prometheusRule:
    enabled: true
```

Two `ServiceMonitor` resources are created with explicit `job="lookout-api"` and `job="lookout-worker"` relabelings so retention-prune alerts (`LookoutPruneStale`, `LookoutPruneFailing`) evaluate against worker targets only (see [`docs/metrics.md`](../../../docs/metrics.md)).

To autoscale workers on queue lag (requires `prometheus-adapter` or KEDA exposing `lookout_queue_lag_seconds`):

```yaml
worker:
  autoscaling:
    enabled: true
    minReplicas: 2
    maxReplicas: 10
    queueLag:
      enabled: true
      metricType: Pods
      metricName: lookout_queue_lag_seconds
      targetAverageValue: "60"
```

## Upgrades and Rollbacks

- Migrations run once per upgrade via the `pre-upgrade` Job (`lookout migrate`) before `api` and `worker` pods roll out.
- **Migrations are forward-only** (see [`docs/releasing.md`](../../../docs/releasing.md#rollback)). Back up Postgres before upgrading across releases that include new migrations.
- `api` and `web` Deployments default to `maxUnavailable: 0, maxSurge: 1` for zero-downtime rolling updates alongside `PodDisruptionBudget` resources (`api.pdb.enabled: true`, `web.pdb.enabled: true`).

## Values Reference

All values are validated by [`values.schema.json`](values.schema.json).

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `image.pullPolicy` | string | `IfNotPresent` | Container image pull policy |
| `image.tag` | string | `""` | Global image tag override (defaults to `.Chart.AppVersion`) |
| `image.backend.repository` | string | `ghcr.io/jusso-dev/lookout-backend` | Backend image repository |
| `image.backend.tag` | string | `""` | Backend image tag override |
| `image.backend.digest` | string | `""` | Backend image digest (`sha256:...`, overrides tag) |
| `image.web.repository` | string | `ghcr.io/jusso-dev/lookout-web` | Web image repository |
| `image.web.tag` | string | `""` | Web image tag override |
| `image.web.digest` | string | `""` | Web image digest (`sha256:...`, overrides tag) |
| `imagePullSecrets` | list | `[]` | Image pull secrets |
| `serviceAccount.create` | bool | `true` | Create a dedicated ServiceAccount |
| `serviceAccount.automountServiceAccountToken` | bool | `false` | Mount Kubernetes API token (keep `false` for least privilege) |
| `podSecurityContext` | object | uid/gid `10001`, `runAsNonRoot: true`, `RuntimeDefault` | Pod-level security context (restricted PSS compliant) |
| `securityContext` | object | `readOnlyRootFilesystem: true`, `drop: [ALL]`, `allowPrivilegeEscalation: false` | Container-level security context (restricted PSS compliant) |
| `postgres.existingSecret` | string | `""` | Existing Secret name containing `DATABASE_URL` (defaults to `<fullname>-postgres`) |
| `postgres.existingSecretKey` | string | `database-url` | Secret key holding `DATABASE_URL` |
| `postgres.port` | int | `5432` | Postgres TCP port (used by NetworkPolicies) |
| `postgresql.enabled` | bool | `false` | Enable optional dev-only single-replica Postgres (NOT for production) |
| `secrets.existingSecret` | string | `""` | Optional shared Secret fallback name |
| `secrets.secretKey.existingSecret` | string | `""` | Existing Secret for `LOOKOUT_SECRET_KEY` |
| `secrets.secretKeyPrevious.existingSecret` | string | `""` | Existing Secret for `LOOKOUT_SECRET_KEY_PREVIOUS` |
| `secrets.smtp.existingSecret` | string | `""` | Existing Secret for `LOOKOUT_SMTP_URL` |
| `secrets.ai.existingSecret` | string | `""` | Existing Secret for `LOOKOUT_AI_API_KEY` |
| `secrets.metrics.existingSecret` | string | `""` | Existing Secret for `LOOKOUT_METRICS_TOKEN` |
| `config.env` | string | `production` | `LOOKOUT_ENV` (`production` or `development`) |
| `config.publicUrl` | string | `http://localhost:8080` | `LOOKOUT_PUBLIC_URL` |
| `config.authMode` | string | `password` | `LOOKOUT_AUTH_MODE` (`password` or `none`) |
| `config.allowInsecure` | bool | `false` | `LOOKOUT_ALLOW_INSECURE` |
| `config.logFormat` | string | `json` | `LOOKOUT_LOG_FORMAT` (`json` or `text`) |
| `config.rustLog` | string | `info,sqlx=warn,hyper=warn,reqwest=warn` | `RUST_LOG` filter |
| `config.trustedProxies` | string | `""` | `LOOKOUT_TRUSTED_PROXIES` comma-separated CIDRs/IPs |
| `config.extraEnv` | map | `{}` | Extra non-secret env vars added to the backend ConfigMap |
| `api.replicas` | int | `1` | API replica count |
| `api.resources` | object | `100m/128Mi` req, `1000m/512Mi` lim | API container resources |
| `api.pdb.enabled` | bool | `true` | Create PodDisruptionBudget for `api` |
| `worker.replicas` | int | `1` | Worker replica count (ignored when `worker.autoscaling.enabled=true`) |
| `worker.resources` | object | `100m/128Mi` req, `1000m/512Mi` lim | Worker container resources |
| `worker.autoscaling.enabled` | bool | `false` | Enable HorizontalPodAutoscaler (`autoscaling/v2`) for workers |
| `worker.autoscaling.queueLag.enabled` | bool | `true` | Scale workers on `lookout_queue_lag_seconds` custom/external metric |
| `worker.pdb.enabled` | bool | `false` | Create PodDisruptionBudget for `worker` |
| `web.replicas` | int | `1` | Web UI replica count |
| `web.resources` | object | `50m/64Mi` req, `500m/128Mi` lim | Web container resources |
| `web.pdb.enabled` | bool | `true` | Create PodDisruptionBudget for `web` |
| `migration.enabled` | bool | `true` | Run `lookout migrate` Job hook on install/upgrade |
| `migration.hook` | string | `pre-install,pre-upgrade` | Helm hook annotations (switches to `post-install,pre-upgrade` when `postgresql.enabled=true`) |
| `browser.enabled` | bool | `false` | Enable optional Epic 8 headless browser sidecar |
| `ingress.enabled` | bool | `false` | Create Ingress routing to `web` |
| `ingress.sseFriendlyAnnotations` | bool | `true` | Add NGINX SSE timeout & buffering annotations |
| `ingress.tls` | list | `[]` | Ingress TLS entries |
| `metrics.enabled` | bool | `false` | Enable Prometheus `/metrics` listener on `api` and `worker` (`:9090`) |
| `metrics.serviceMonitor.enabled` | bool | `false` | Create Prometheus Operator `ServiceMonitor` resources |
| `metrics.prometheusRule.enabled` | bool | `false` | Create Prometheus Operator `PrometheusRule` alerts |
| `networkPolicy.enabled` | bool | `false` | Enable deny-by-default NetworkPolicies with worker egress restrictions |
| `networkPolicy.postgres.cidrs` | list | `[]` | Allowed external Postgres CIDRs |
| `networkPolicy.worker.blockedCidrs` | list | RFC1918 + link-local + CGNAT + loopback | CIDRs blocked from worker egress (SSRF defence in depth) |

See [`values.yaml`](values.yaml) and [`docs/configuration.md`](../../../docs/configuration.md) for the complete list of configuration keys.
