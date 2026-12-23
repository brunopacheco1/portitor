#!/usr/bin/env bash
# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
#
# The demo in Docker Compose (scenarios/two-party/compose.yaml): a provider
# and a consumer, each a connector with its identity component, the data
# space's portitor-issuer, a data server and the PostgreSQL server that
# holds a database for each component, each in its own container.
# Runs the checks of scenarios/two-party/steps.sh from this machine, then removes
# everything, volumes included.
#
#  1. Secrets, in scenarios/two-party/run/ (the database's test CA,
#     certificate and passwords in run/database/, OpenBao's root token in
#     run/openbao/).
#  2. OpenBao first, with a signing key, a policy and a token for the
#     issuer and each identity, and the authority's bundle key
#     (scripts/openbao-lib.sh); the HealthDCAT-AP demo bundle, built and
#     signed with that key and the issuer image (scripts/demo-bundle.sh)
#     into run/issuer/bundle/, which the issuer serves; then the rest.
#  3. The issuer registers both participants; each identity asks it for
#     its credentials through its own management API and waits for the
#     delivery (as scenarios/two-party/run-local.sh).
#  4. A key change in OpenBao while the data space runs (ADR 0033): DSP
#     requests keep working before, during and after it, and the
#     provider's DID document lists both key versions.
#  5. The demo steps (they end with the consumer's membership revoked).
#
# Usage: scenarios/two-party/run.sh [connector image [identity image [issuer image]]]
#   Without images it uses the compose file's defaults (the release images).
# Environment:
#   KEEP=1       leave the containers running, and run/, at the end
#   EXTRA_COMPOSE=scenarios/two-party/observability.yaml
#                one more Compose file, used with compose.yaml: the
#                optional observability stack, or replicas.yaml (the
#                provider as two connectors behind nginx, 1.3 images on)
#   CONTAINER_ENGINE=docker|podman
#                the container engine; without it, docker if it answers,
#                then podman (scripts/container-engine.sh)
# Needs Docker or Podman with Docker Compose (docs/TESTING.md, "Docker or
# Podman"), bash 4.4 or later, curl, jq and openssl.

set -euo pipefail
# shellcheck source=scripts/require-bash.sh
source "$(dirname "$0")/../../scripts/require-bash.sh"

cd "$(dirname "$0")/../.."
if [[ $# -gt 0 ]]; then export PORTITOR_IMAGE=$1; fi
if [[ $# -gt 1 ]]; then export PORTITOR_IDENTITY_IMAGE=$2; fi
if [[ $# -gt 2 ]]; then export PORTITOR_ISSUER_IMAGE=$3; fi
# S3=1: object storage too (RustFS, the push and s3:// source steps; ADR
# 0027). Needs connector images from 1.1 on.
S3=${S3:-0}
# ENGINE_COMPOSE: `docker compose` or `podman compose`
# shellcheck source=scripts/container-engine.sh
source scripts/container-engine.sh
# shellcheck source=scripts/demo-database.sh
source scripts/demo-database.sh
COMPOSE=("${ENGINE_COMPOSE[@]}" -f scenarios/two-party/compose.yaml)
if [[ -n ${EXTRA_COMPOSE:-} ]]; then COMPOSE+=(-f "$EXTRA_COMPOSE"); fi
if [[ $S3 == 1 ]]; then COMPOSE+=(--profile s3); fi
# shellcheck source=scripts/openbao-lib.sh
source scripts/openbao-lib.sh
OPENBAO_EXEC=("${COMPOSE[@]}" exec -T openbao)
# the components whose keys are in OpenBao, by their Compose service name
# (also the name of each one's key, policy and token)
SIGNERS=(issuer provider-identity consumer-identity)
RUN=scenarios/two-party/run

# who is who (compose.yaml)
AUTHORITY=did:web:issuer%3A8070
ISSUER_MANAGEMENT=http://127.0.0.1:18071
MEMBER_OF="Portitor interop dataspace" # the claim the members' offers check
PROVIDER_ID=did:web:provider-identity%3A8090
CONSUMER_ID=did:web:consumer-identity%3A8090

step() { printf '\n== %s\n' "$*"; }
fail() {
  printf 'FAILED: %s\n' "$*" >&2
  exit 1
}

wait_for() { # url
  local url=$1
  for _ in $(seq 1 100); do
    curl -sf "$url" >/dev/null && return 0
    sleep 0.2
  done
  fail "$url did not answer"
}

# --- 1. keys and secrets -----------------------------------------------------

step "Write the keys and the secrets into $RUN"
# containers and volumes left by an earlier run with KEEP=1 still use the
# old keys: remove them first, so this run starts clean
"${COMPOSE[@]}" down --volumes --remove-orphans >/dev/null 2>&1 || true
rm -rf "$RUN"
mkdir -p "$RUN/issuer"
openssl rand -hex 32 >"$RUN/issuer/management.key"
for participant in provider consumer; do
  mkdir -p "$RUN/$participant"
  openssl rand -hex 32 >"$RUN/$participant/identity-management.key"
  openssl rand -hex 32 >"$RUN/$participant/sts-client-secret"
done
openssl rand -hex 32 >"$RUN/consumer/management.key"
openssl rand -hex 32 >"$RUN/provider/management.key"
# the database: a test CA, the server's certificate and one password per
# component (scripts/demo-database.sh)
write_database_secrets "$RUN/database" issuer provider_identity provider_connector \
  consumer_identity consumer_connector
# OpenBao's root token, and a file for each component's token, written
# once OpenBao runs (step 2); the signing keys are made in OpenBao
openbao_prepare "$RUN/openbao" "${SIGNERS[@]}"
# the provider's datasets; with S3=1 one of them from its bucket, and
# one that also offers push
if [[ $S3 == 1 ]]; then
  jq -f scenarios/two-party/s3-datasets.jq examples/healthdcat-datasets.json >"$RUN/datasets.json"
  # the object store's keys, for this run only; compose.yaml passes them
  # on as the connectors' AWS_* settings
  DEMO_S3_ACCESS_KEY=demo-$(openssl rand -hex 8)
  DEMO_S3_SECRET_KEY=$(openssl rand -hex 32)
  export DEMO_S3_ACCESS_KEY DEMO_S3_SECRET_KEY DEMO_PUSH_BUCKET=consumer-push
else
  cp examples/healthdcat-datasets.json "$RUN/datasets.json"
fi

cleanup() {
  status=$?
  if [[ -n ${LOG_FOLLOWER:-} ]]; then kill "$LOG_FOLLOWER" 2>/dev/null || true; fi
  if [[ $status -ne 0 ]]; then "${COMPOSE[@]}" logs --no-color --tail 30 >&2 || true; fi
  if [[ ${KEEP:-} != 1 ]]; then
    "${COMPOSE[@]}" down --volumes --remove-orphans >/dev/null 2>&1 || true
    rm -rf "$RUN"
  fi
  exit "$status"
}
trap cleanup EXIT

# --- 2. OpenBao, the bundle, start ------------------------------------------

step "Start OpenBao; a key, a policy and a token for the issuer and each identity, and the bundle key"
chmod -R a+rX "$RUN" # OpenBao's image runs as its own user and reads the root token
"${COMPOSE[@]}" up -d --quiet-pull openbao
openbao_wait || fail "OpenBao did not start"
openbao_setup "$RUN/openbao" "${SIGNERS[@]}" || fail "set up OpenBao"
# the authority's bundle key: its own transit key, one version
openbao_bundle_key "$RUN/openbao" issuer-bundle issuer || fail "the bundle key in OpenBao"

step "Build and sign the HealthDCAT-AP demo bundle with the issuer image"
# `portitor-issuer bundle build`, run in the issuer's image with this
# folder mounted at the same path; the bundle key is its own transit key
# in OpenBao, signed with the build token (scripts/openbao-lib.sh)
cat >"$RUN/issuer-command" <<SCRIPT
#!/bin/sh
exec ${COMPOSE[*]} run --rm --no-deps -q --user "$(engine_bind_mount_user)" \\
  -e PORTITOR_OPENBAO_TOKEN_FILE="$PWD/$RUN/openbao/issuer-bundle-build.token" \\
  -v "$PWD:$PWD" -w "$PWD" issuer "\$@"
SCRIPT
chmod +x "$RUN/issuer-command"
mkdir -p "$RUN/issuer/bundle/bundles" # before the engine makes the mount point, as root
AUTHORITY=$AUTHORITY BUNDLE_OPENBAO_KEY=issuer-bundle \
  scripts/demo-bundle.sh "$RUN/issuer/bundle" "$RUN/issuer-command" >/dev/null ||
  fail "build the demo bundle"
# the images run as user 65532 and must read them
chmod -R a+rX "$RUN"

step "Start the data space"
# --no-recreate: Compose would make the openbao container again, and
# OpenBao in dev mode would lose the keys made above
"${COMPOSE[@]}" up -d --quiet-pull --no-recreate
wait_for "$ISSUER_MANAGEMENT/health"
wait_for http://127.0.0.1:18083/health
wait_for http://127.0.0.1:18093/health
# the connectors start last, and the checks from step 4 on need both
wait_for http://127.0.0.1:18080/health
wait_for http://127.0.0.1:18091/health

# --- 3. the credentials -------------------------------------------------------

issuer_api() { # method path [body]: the issuer's management API
  local method=$1 path=$2 body=${3-}
  local args=(-sS --fail-with-body -X "$method" "$ISSUER_MANAGEMENT$path"
    -H "authorization: Bearer $(cat "$RUN/issuer/management.key")")
  if [[ $# -gt 2 ]]; then args+=(-H 'content-type: application/json' -d "$body"); fi
  curl "${args[@]}"
}

register() { # did claims-json
  local did=$1 claims=$2
  issuer_api POST /v1/participants "$(jq -nc --arg did "$did" --argjson claims "$claims" \
    '{did: $did, claims: $claims}')" >/dev/null || fail "register $did"
}

request_credentials() { # name management-port credential-id...: asks, then waits for the delivery
  local name=$1 port=$2
  shift 2 # the rest: the credential ids
  local key ids answer holder_pid view status
  key=$(cat "$RUN/$name/identity-management.key")
  ids=$(printf '%s\n' "$@" | jq -R . | jq -sc .)
  # the answer is kept, so that a refusal shows the identity's reason
  answer=$(curl -sS --fail-with-body -X POST "http://127.0.0.1:$port/v1/credential-requests" \
    -H "authorization: Bearer $key" -H 'content-type: application/json' \
    -d "$(jq -nc --arg issuer "$AUTHORITY" --argjson ids "$ids" '{issuerDid: $issuer, credentialIds: $ids}')") ||
    fail "the $name's credential request: $answer"
  holder_pid=$(jq -r '.holderPid' <<<"$answer")
  for _ in $(seq 1 100); do
    view=$(curl -sf "http://127.0.0.1:$port/v1/credential-requests/$holder_pid" \
      -H "authorization: Bearer $key") || fail "read the $name's credential request"
    status=$(jq -r '.status' <<<"$view")
    case $status in
      ISSUED) return 0 ;;
      REJECTED) fail "the issuer rejected the $name's request: $view" ;;
    esac
    sleep 0.2
  done
  fail "the $name's credentials did not arrive: $view"
}

step "The issuer registers both participants; each identity asks it for its credentials"
register "$PROVIDER_ID" "$(jq -nc --arg m "$MEMBER_OF" '{memberOf: $m}')"
register "$CONSUMER_ID" "$(jq -nc --arg m "$MEMBER_OF" '{memberOf: $m, processing: "eu"}')"
request_credentials provider 18083 membership-vc20
request_credentials consumer 18093 membership-vc20 data-processor-vc20

# --- 4. a key change in OpenBao ----------------------------------------------

# The release 1.6 exit criterion (ADR 0033): the provider's identity key
# changes in OpenBao while the data space runs, and no DSP request fails.
# The provider's identity lists a new version in its DID document at once
# and signs with it once it is 20 seconds old
# (PORTITOR_OPENBAO_SIGNING_DELAY_SECONDS); every component reuses a DID
# document for at most 10 seconds (compose.yaml). The consumer's identity
# verifies the provider's signature each time the provider asks for the
# consumer's credentials, so each catalog request below needs it.

provider_kids() { # the key ids in the provider's DID document, as a JSON list
  curl -sf http://127.0.0.1:18082/.well-known/did.json | jq -c '[.verificationMethod[].id]'
}

provider_signing_kid() { # the kid of a token the provider's STS signs now
  local token header
  token=$(curl -sf -X POST http://127.0.0.1:18082/sts/token \
    --data-urlencode grant_type=client_credentials --data-urlencode "client_id=$PROVIDER_ID" \
    --data-urlencode "client_secret=$(cat "$RUN/provider/sts-client-secret")" \
    --data-urlencode "audience=$CONSUMER_ID" | jq -r '.access_token') || return 1
  header=${token%%.*}
  # base64url to base64, padded
  header=$(tr '_-' '/+' <<<"$header")
  while ((${#header} % 4)); do header+='='; done
  base64 -d <<<"$header" | jq -r '.kid'
}

consumer_catalog() { # the consumer reads the provider's catalog: prints it
  curl -sf -X POST http://127.0.0.1:18091/v1/catalog/request \
    -H "authorization: Bearer $(cat "$RUN/consumer/management.key")" -H 'content-type: application/json' \
    -d "$(jq -nc --arg addr "http://provider:8080/dsp/2025-1" --arg id "$PROVIDER_ID" \
      '{counterPartyAddress: $addr, counterPartyId: $id, protocol: "dataspace-protocol-http:2025-1"}')"
}

step "A key change in OpenBao: before it, one key version, which signs"
KIDS=$(provider_kids) || fail "the provider's DID document"
OLD_KID=$(provider_signing_kid) || fail "a token from the provider's STS"
[[ $(jq 'length' <<<"$KIDS") == 1 && $(jq -r '.[0]' <<<"$KIDS") == "$OLD_KID" ]] ||
  fail "expected one key, the one that signs ($OLD_KID): $KIDS"
consumer_catalog >/dev/null || fail "catalog request before the key change"
echo "the provider's DID document lists $KIDS; tokens are signed with it; the catalog request works"

step "The operator rotates the provider identity's key in OpenBao; DSP requests go on meanwhile"
openbao_rotate provider-identity || fail "rotate the key in OpenBao"
ROTATED_AT=$SECONDS
echo "OpenBao: version $(openbao_key_versions provider-identity | jq '.data.latest_version') of provider-identity made"
REQUESTS=0
NEW_KID=$OLD_KID
LISTED_AT=
while [[ $NEW_KID == "$OLD_KID" ]]; do
  ((SECONDS - ROTATED_AT < 90)) || fail "the new key version did not sign within 90 seconds"
  consumer_catalog >/dev/null ||
    fail "catalog request $((REQUESTS + 1)), $((SECONDS - ROTATED_AT)) seconds after the key change"
  REQUESTS=$((REQUESTS + 1))
  KIDS=$(provider_kids) || fail "the provider's DID document"
  if [[ -z $LISTED_AT && $(jq 'length' <<<"$KIDS") == 2 ]]; then
    LISTED_AT=$((SECONDS - ROTATED_AT))
    echo "after ${LISTED_AT}s the DID document lists both versions; the old one still signs"
  fi
  NEW_KID=$(provider_signing_kid) || fail "a token from the provider's STS"
  sleep 1
done
[[ -n $LISTED_AT ]] || fail "the new version signs, but was never listed beside the old one first"
echo "after $((SECONDS - ROTATED_AT))s the new version signs ($NEW_KID); $REQUESTS catalog requests meanwhile, none refused"

step "After the key change: both versions listed, the new one signs, the whole exchange works"
KIDS=$(provider_kids) || fail "the provider's DID document"
jq -e --arg old "$OLD_KID" --arg new "$NEW_KID" 'length == 2 and index($old) != null and index($new) != null' \
  <<<"$KIDS" >/dev/null || fail "the DID document does not list both versions: $KIDS"
echo "the provider's DID document lists $KIDS"
CATALOG=$(consumer_catalog) || fail "catalog request after the key change"
OFFER=$(jq -c '.dataset[] | select(.["@id"] == "https://provider.example/datasets/hospital-admissions")
  | .hasPolicy[] | select(.["@id"] == "hospital-admissions:offer:until-2030")' <<<"$CATALOG")
[[ -n $OFFER ]] || fail "no hospital-admissions offer in the catalog"
PID=$(curl -sf -X POST http://127.0.0.1:18091/v1/negotiations \
  -H "authorization: Bearer $(cat "$RUN/consumer/management.key")" -H 'content-type: application/json' \
  -d "$(jq -nc --arg addr "http://provider:8080/dsp/2025-1" --arg id "$PROVIDER_ID" --argjson offer "$OFFER" \
    '{counterPartyAddress: $addr, counterPartyId: $id,
      datasetId: "https://provider.example/datasets/hospital-admissions", offer: $offer}')" |
  jq -r '.consumerPid') || fail "start a negotiation after the key change"
STATE=
for _ in $(seq 1 100); do
  STATE=$(curl -sf "http://127.0.0.1:18091/v1/negotiations/$PID" \
    -H "authorization: Bearer $(cat "$RUN/consumer/management.key")" | jq -r '.state') ||
    fail "read the negotiation"
  [[ $STATE == FINALIZED || $STATE == TERMINATED ]] && break
  sleep 0.2
done
[[ $STATE == FINALIZED ]] || fail "the negotiation after the key change: $STATE"
echo "a negotiation after the key change: FINALIZED"

# --- 5. the demo steps ------------------------------------------------------

# the provider's log, followed into a file, for the audit line check; with
# replicas.yaml the provider is two connectors, provider-1 and provider-2
mapfile -t PROVIDER_SERVICES < <("${COMPOSE[@]}" config --services | grep -E '^provider(-[0-9]+)?$')
"${COMPOSE[@]}" logs --no-color --no-log-prefix -f "${PROVIDER_SERVICES[@]}" >"$RUN/provider.log" 2>&1 &
LOG_FOLLOWER=$!

if [[ $S3 == 1 ]]; then
  export S3_ENDPOINT=http://127.0.0.1:18100 S3_ACCESS_KEY=$DEMO_S3_ACCESS_KEY \
    CONSUMER_PUBLIC=http://127.0.0.1:18090 \
    S3_SECRET_KEY=$DEMO_S3_SECRET_KEY
fi
PROVIDER=http://provider:8080 HERE=http://127.0.0.1:18080 \
  PROVIDER_MANAGEMENT=http://127.0.0.1:18081 PROVIDER_KEY_FILE="$RUN/provider/management.key" \
  MANAGEMENT=http://127.0.0.1:18091 KEY_FILE="$RUN/consumer/management.key" \
  CONSUMER_ID="$CONSUMER_ID" PROVIDER_ID="$PROVIDER_ID" \
  ISSUER_MANAGEMENT="$ISSUER_MANAGEMENT" ISSUER_KEY_FILE="$RUN/issuer/management.key" \
  PROVIDER_LOG="$RUN/provider.log" \
  DATA=examples/data scenarios/two-party/steps.sh

