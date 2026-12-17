#!/usr/bin/env bash
# Validate the Lookout Helm chart locally and in CI (#181-#187):
# - helm lint across multiple value scenarios
# - negative values.schema.json validation tests
# - helm template + kubeconform strict schema validation (latest two K8s minors)
# - unit assertions on security contexts, probes, secrets, NetworkPolicies, HPA, PDB, Ingress
set -euo pipefail

CHART_DIR="${1:-deploy/helm/lookout}"
K8S_VERSIONS=(1.36.0 1.37.0)
CRD_SCHEMA="https://raw.githubusercontent.com/datreeio/CRDs-catalog/main/{{.Group}}/{{.ResourceKind}}_{{.ResourceAPIVersion}}.json"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

pass() { printf 'ok    %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*" >&2; exit 1; }

command -v helm >/dev/null || fail "helm is required"
command -v kubeconform >/dev/null || fail "kubeconform is required"
command -v python3 >/dev/null || fail "python3 is required"

# 1. Lint across value scenarios
echo "==> helm lint scenarios"
helm lint --strict "$CHART_DIR"
pass "helm lint (default)"

helm lint --strict "$CHART_DIR" -f "$CHART_DIR/examples/values-production.yaml"
pass "helm lint (production)"

helm lint --strict "$CHART_DIR" -f "$CHART_DIR/examples/values-ingress-tls.yaml"
pass "helm lint (ingress + TLS)"

helm lint --strict "$CHART_DIR" -f "$CHART_DIR/examples/values-dev-postgres.yaml"
pass "helm lint (dev postgres)"

helm lint --strict "$CHART_DIR" \
  -f "$CHART_DIR/examples/values-production.yaml" \
  -f "$CHART_DIR/examples/values-ingress-tls.yaml" \
  --set browser.enabled=true \
  --set worker.autoscaling.queueLag.metricType=External \
  --set worker.autoscaling.targetCPUUtilizationPercentage=75
pass "helm lint (all optional features enabled)"

# 2. Negative values.schema.json tests
echo "==> values.schema.json negative validation"
expect_schema_fail() {
  local label=$1
  shift
  if helm template test "$CHART_DIR" "$@" > /dev/null 2>&1; then
    fail "schema should have rejected: $label"
  fi
  pass "schema rejected: $label"
}

expect_schema_fail "invalid config.env" --set config.env=staging
expect_schema_fail "invalid config.authMode" --set config.authMode=oidc
expect_schema_fail "invalid config.logFormat" --set config.logFormat=xml
expect_schema_fail "negative api.replicas" --set api.replicas=-1
expect_schema_fail "unknown top-level key" --set unknownKey=true
expect_schema_fail "invalid publicUrl scheme" --set config.publicUrl=ftp://example.com
expect_schema_fail "invalid ai provider" --set config.ai.provider=anthropic

# 3. Render scenarios & validate with kubeconform against latest two K8s minors
echo "==> helm template + kubeconform"
render_and_validate() {
  local name=$1
  shift
  local out="$tmp/${name}.yaml"
  helm template lookout "$CHART_DIR" --namespace lookout --include-crds "$@" > "$out"
  for k8s_ver in "${K8S_VERSIONS[@]}"; do
    kubeconform \
      -strict \
      -summary \
      -kubernetes-version "$k8s_ver" \
      -schema-location default \
      -schema-location "$CRD_SCHEMA" \
      "$out"
  done
  pass "kubeconform (${K8S_VERSIONS[*]}): $name"
}

render_and_validate "default"
render_and_validate "production" -f "$CHART_DIR/examples/values-production.yaml"
render_and_validate "ingress-tls" -f "$CHART_DIR/examples/values-ingress-tls.yaml"
render_and_validate "dev-postgres" -f "$CHART_DIR/examples/values-dev-postgres.yaml"
render_and_validate "full" \
  -f "$CHART_DIR/examples/values-production.yaml" \
  -f "$CHART_DIR/examples/values-ingress-tls.yaml" \
  --set browser.enabled=true \
  --set postgresql.enabled=true \
  --set postgresql.storage.persistence=true \
  --set secrets.smtp.existingSecret=lookout-smtp \
  --set secrets.ai.existingSecret=lookout-ai \
  --set secrets.secretKeyPrevious.existingSecret=lookout-secrets \
  --set config.alerts.smtpFrom='Lookout <lookout@example.com>' \
  --set config.ai.provider=openai-compatible \
  --set config.ai.baseUrl=https://api.openai.com/v1 \
  --set config.ai.model=gpt-4o-mini

# 4. Template unit assertions (security contexts, probes, secrets, networkPolicy, HPA, PDB, Ingress, NOTES)
echo "==> template unit assertions"
yaml_to_json() {
  local src=$1 dst=$2
  if command -v yq >/dev/null 2>&1; then
    yq eval-all '[.]' -o=json "$src" > "$dst"
  else
    python3 -c 'import json, sys, yaml; docs = [d for d in yaml.safe_load_all(open(sys.argv[1])) if d]; json.dump(docs, open(sys.argv[2], "w"))' "$src" "$dst"
  fi
}

yaml_to_json "$CHART_DIR/values.yaml" "$tmp/values.json"
yaml_to_json "$tmp/default.yaml" "$tmp/default.json"
yaml_to_json "$tmp/production.yaml" "$tmp/production.json"
yaml_to_json "$tmp/ingress-tls.yaml" "$tmp/ingress-tls.json"
yaml_to_json "$tmp/full.yaml" "$tmp/full.json"

python3 -I - "$CHART_DIR" "$tmp/values.json" "$tmp/default.json" "$tmp/production.json" "$tmp/ingress-tls.json" "$tmp/full.json" <<'PY'
import json, subprocess, sys

chart_dir, values_path, default_path, prod_path, ingress_path, full_path = sys.argv[1:7]

def load_docs(path):
    with open(path) as f:
        data = json.load(f)
    return [d for d in data if d]

# A. Ensure values.yaml has no hardcoded secret values (passwords/keys/tokens)
values = load_docs(values_path)[0]
assert values["postgres"]["existingSecret"] == "", "postgres.existingSecret must default empty"
assert values["secrets"]["existingSecret"] == "", "secrets.existingSecret must default empty"
for k in ("secretKey", "secretKeyPrevious", "smtp", "ai", "metrics"):
    assert values["secrets"][k]["existingSecret"] == "", f"secrets.{k}.existingSecret must default empty"
    assert "value" not in values["secrets"][k], f"secrets.{k} must not accept inline value"
assert "password" not in values["postgresql"]["auth"], "postgresql.auth must not have inline password"
print("ok    no default secret values in values.yaml")

# B. Restricted Pod Security Standard & automountServiceAccountToken=false on ALL pod specs
def check_pod_security(doc, source):
    kind = doc["kind"]
    name = doc["metadata"]["name"]
    if kind in ("Deployment", "StatefulSet", "Job"):
        pod_spec = doc["spec"]["template"]["spec"]
    elif kind == "Pod":
        pod_spec = doc["spec"]
    else:
        return
    assert pod_spec.get("automountServiceAccountToken") is False, f"{source}: {kind}/{name} must set automountServiceAccountToken=false"
    psc = pod_spec.get("securityContext", {})
    assert psc.get("runAsNonRoot") is True, f"{source}: {kind}/{name} pod must set runAsNonRoot=true"
    assert psc.get("seccompProfile", {}).get("type") == "RuntimeDefault", f"{source}: {kind}/{name} pod must set seccompProfile=RuntimeDefault"
    for c in pod_spec.get("containers", []):
        sc = c.get("securityContext", {})
        assert sc.get("allowPrivilegeEscalation") is False, f"{source}: {kind}/{name}/{c['name']} allowPrivilegeEscalation must be false"
        assert sc.get("readOnlyRootFilesystem") is True, f"{source}: {kind}/{name}/{c['name']} readOnlyRootFilesystem must be true"
        assert sc.get("runAsNonRoot") is True, f"{source}: {kind}/{name}/{c['name']} runAsNonRoot must be true"
        assert "ALL" in sc.get("capabilities", {}).get("drop", []), f"{source}: {kind}/{name}/{c['name']} must drop ALL capabilities"
        assert sc.get("seccompProfile", {}).get("type") == "RuntimeDefault", f"{source}: {kind}/{name}/{c['name']} seccompProfile must be RuntimeDefault"

for label, p in [("default", default_path), ("full", full_path)]:
    docs = load_docs(p)
    for d in docs:
        check_pod_security(d, label)
        if d["kind"] == "ServiceAccount":
            assert d.get("automountServiceAccountToken") is False, f"{label}: ServiceAccount must set automountServiceAccountToken=false"
        assert d["kind"] != "Secret", f"{label}: chart must never create inline Secret resources"
print("ok    restricted Pod Security Standard & no inline Secrets across all workloads")

# C. API & Web probes + Migration Job hook + PDBs
default_docs = {(d["kind"], d["metadata"]["name"]): d for d in load_docs(default_path)}
api_dep = default_docs[("Deployment", "lookout-api")]
api_c = api_dep["spec"]["template"]["spec"]["containers"][0]
assert api_c["args"] == ["serve"]
assert api_c["startupProbe"]["httpGet"]["path"] == "/healthz"
assert api_c["livenessProbe"]["httpGet"]["path"] == "/healthz"
assert api_c["readinessProbe"]["httpGet"]["path"] == "/readyz"

web_dep = default_docs[("Deployment", "lookout-web")]
web_c = web_dep["spec"]["template"]["spec"]["containers"][0]
assert web_c["startupProbe"]["httpGet"]["path"] == "/nginx-health"
assert web_c["livenessProbe"]["httpGet"]["path"] == "/nginx-health"
assert web_c["readinessProbe"]["httpGet"]["path"] == "/nginx-health"
web_env = {e["name"]: e["value"] for e in web_c["env"]}
assert web_env["LOOKOUT_WEB_API_UPSTREAM"] == "http://lookout-api.lookout.svc.cluster.local:8080", f"unexpected upstream: {web_env['LOOKOUT_WEB_API_UPSTREAM']}"

mig_job = default_docs[("Job", "lookout-migrate")]
assert mig_job["metadata"]["annotations"]["helm.sh/hook"] == "pre-install,pre-upgrade"
assert mig_job["spec"]["parallelism"] == 1
assert mig_job["spec"]["completions"] == 1
mig_env_names = {e["name"] for e in mig_job["spec"]["template"]["spec"]["containers"][0]["env"]}
assert "DATABASE_URL" in mig_env_names
assert "LOOKOUT_SMTP_URL" not in mig_env_names
assert "LOOKOUT_AI_API_KEY" not in mig_env_names

assert ("PodDisruptionBudget", "lookout-api") in default_docs
assert ("PodDisruptionBudget", "lookout-web") in default_docs

# Ensure large integer ConfigMap values render as decimal strings (never scientific notation)
cm_data = default_docs[("ConfigMap", "lookout-config")]["data"]
assert cm_data["LOOKOUT_MAX_BODY_BYTES"] == "5242880", f"bad LOOKOUT_MAX_BODY_BYTES: {cm_data['LOOKOUT_MAX_BODY_BYTES']}"
assert cm_data["LOOKOUT_MAX_IMPORT_BYTES"] == "52428800", f"bad LOOKOUT_MAX_IMPORT_BYTES: {cm_data['LOOKOUT_MAX_IMPORT_BYTES']}"
for k, v in cm_data.items():
    assert "e+" not in v and "E+" not in v, f"scientific notation in ConfigMap {k}={v}"
print("ok    probes, migration hook, PDBs, and ConfigMap integer formatting verified")

# D. Production HPA + NetworkPolicies + ServiceMonitor + PrometheusRule
prod_docs = {(d["kind"], d["metadata"]["name"]): d for d in load_docs(prod_path)}
hpa = prod_docs[("HorizontalPodAutoscaler", "lookout-worker")]
assert hpa["apiVersion"] == "autoscaling/v2"
assert hpa["spec"]["metrics"][0]["pods"]["metric"]["name"] == "lookout_queue_lag_seconds"
# Worker Deployment must omit replicas when HPA is enabled
worker_dep = prod_docs[("Deployment", "lookout-worker")]
assert "replicas" not in worker_dep["spec"], "worker Deployment should omit spec.replicas when HPA is enabled"

# Default deny + worker egress restrictions
deny_np = prod_docs[("NetworkPolicy", "lookout-default-deny")]
assert set(deny_np["spec"]["policyTypes"]) == {"Ingress", "Egress"}
assert "ingress" not in deny_np["spec"] and "egress" not in deny_np["spec"]

worker_np = prod_docs[("NetworkPolicy", "lookout-worker")]
ip_blocks = [
    to["ipBlock"]
    for rule in worker_np["spec"]["egress"]
    for to in rule.get("to", [])
    if "ipBlock" in to and to["ipBlock"].get("cidr") == "0.0.0.0/0"
]
assert len(ip_blocks) == 1, "worker NetworkPolicy must have 0.0.0.0/0 internet egress with except CIDRs"
except_cidrs = set(ip_blocks[0].get("except", []))
for required_block in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.0.0/16", "127.0.0.0/8"):
    assert required_block in except_cidrs, f"worker egress must block {required_block}"

assert ("ServiceMonitor", "lookout-api") in prod_docs
assert ("ServiceMonitor", "lookout-worker") in prod_docs
assert ("PrometheusRule", "lookout") in prod_docs
print("ok    HPA, deny-by-default NetworkPolicies, worker SSRF egress block, ServiceMonitor & PrometheusRule verified")

# E. Ingress SSE annotations & TLS + routes only to web
ing_docs = {(d["kind"], d["metadata"]["name"]): d for d in load_docs(ingress_path)}
ing = ing_docs[("Ingress", "lookout")]
ann = ing["metadata"]["annotations"]
assert ann["nginx.ingress.kubernetes.io/proxy-buffering"] == "off"
assert ann["nginx.ingress.kubernetes.io/proxy-read-timeout"] == "3600"
assert ing["spec"]["tls"][0]["secretName"] == "lookout-tls"
backend_svc = ing["spec"]["rules"][0]["http"]["paths"][0]["backend"]["service"]["name"]
assert backend_svc == "lookout-web", f"Ingress must route only to web, got {backend_svc}"
print("ok    Ingress SSE annotations, TLS, and web-only backend verified")

# F. NOTES.txt prints warning when authMode=none (rendered offline via dry-run=client)
import os
env = dict(os.environ, KUBECONFIG="/dev/null")
notes = subprocess.check_output(
    ["helm", "install", "lookout", chart_dir, "--dry-run=client", "--set", "config.authMode=none"],
    text=True,
    env=env,
)
assert "WARNING: Authentication is DISABLED" in notes
print("ok    NOTES.txt warns when config.authMode=none")
PY

echo "All Helm chart checks passed."
