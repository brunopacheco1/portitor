#!/usr/bin/env bash
# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
#
# The hdab-intermediary scenario (README.md) in Docker Compose
# (compose.yaml): Digital Lux Trust, Lux Biobank, Lux Biomedicine Lab, the
# HDAB and Schuman Clinical Research. Starts them, runs the steps
# (steps.sh) from this machine, then removes everything, volumes
# included.
#
#  1. Secrets, in run/, those of the HDAB's issuer among them (OpenBao's
#     root token in run/openbao/),
#     and the keys of the lab's and Schuman's object storage (RustFS),
#     for this run only; the HealthDCAT-AP bundle, built
#     and signed with the issuer image (scripts/demo-bundle.sh) into
#     run/authority/bundle/; the HDAB's datasets with its pilot offer,
#     which ends PILOT_SECONDS from now.
#  2. Docker Compose up: OpenBao and the HDAB's Keycloak first, then a
#     signing key, a policy and a token for each issuer and identity, and
#     the authority's bundle key (scripts/openbao-lib.sh), which signs the
#     bundle of step 1, and the HDAB's realm in Keycloak
#     (scripts/keycloak-lib.sh): its users, its components' audiences and
#     its console's client; then the rest, the HDAB's operator console
#     (ADR 0035) among them.
#  3. The authority registers the four participants with their claims;
#     each identity asks it for its credentials. (The HDAB's issuer
#     grants Schuman's data permit in steps.sh.)
#  4. steps.sh.
#  5. console-check.sh: the HDAB's people sign in to its console through
#     oauth2-proxy and act with their own tokens.
#
# With KEEP=1, open http://localhost:18141 in a browser afterwards and
# sign in as "operator" or "reader" (README.md, "The operator console").
#
# Usage: scenarios/hdab-intermediary/run.sh [connector image [identity image [issuer image [console image]]]]
#   Without images it uses the compose file's defaults (the release images).
#   Step 6 (access tokens, ADR 0034) needs images from 1.7 on.
#   Step 1 pushes into object storage (ADR 0027), so the connector image
#   must be 1.1 or later: with a 1.0 image run.sh stops before it starts
#   anything.
# Environment:
#   KEEP=1            leave the containers running, and run/, at the end
#   PILOT_SECONDS=n   how long the HDAB's pilot offer lasts (default 150);
#                     step 7 waits for its end
#   CONTAINER_ENGINE=docker|podman
#                     the container engine (scripts/container-engine.sh)
# Needs Docker or Podman with Docker Compose (docs/TESTING.md, "Docker or
# Podman"), bash 4.4 or later, curl, jq and openssl.

set -euo pipefail
# shellcheck source=scripts/require-bash.sh
source "$(dirname "$0")/../../scripts/require-bash.sh"

cd "$(dirname "$0")/../.."
if [[ $# -gt 0 ]]; then export PORTITOR_IMAGE=$1; fi
if [[ $# -gt 1 ]]; then export PORTITOR_IDENTITY_IMAGE=$2; fi
if [[ $# -gt 2 ]]; then export PORTITOR_ISSUER_IMAGE=$3; fi
if [[ $# -gt 3 ]]; then export PORTITOR_CONSOLE_IMAGE=$4; fi
# shellcheck source=scripts/container-engine.sh
source scripts/container-engine.sh
DIR=scenarios/hdab-intermediary
RUN=$DIR/run
COMPOSE=("${ENGINE_COMPOSE[@]}" -f "$DIR/compose.yaml")
PILOT_SECONDS=${PILOT_SECONDS:-150}

# who is who (compose.yaml)
AUTHORITY=did:web:authority%3A8070
MEMBER_OF="Lux health data space"
PARTICIPANTS=(biobank lab hdab schuman)
declare -A ISSUER_MANAGEMENT=([authority]=http://127.0.0.1:18071 [hdab-issuer]=http://127.0.0.1:18125)
declare -A IDENTITY_MANAGEMENT=([biobank]=http://127.0.0.1:18103 [lab]=http://127.0.0.1:18113
  [hdab]=http://127.0.0.1:18123 [schuman]=http://127.0.0.1:18133)
declare -A MANAGEMENT=([biobank]=http://127.0.0.1:18101 [lab]=http://127.0.0.1:18111
  [hdab]=http://127.0.0.1:18121 [schuman]=http://127.0.0.1:18131)
# shellcheck source=scripts/scenario-lib.sh
source scripts/scenario-lib.sh
# shellcheck source=scripts/demo-database.sh
source scripts/demo-database.sh # write_database_secrets
# shellcheck source=scripts/openbao-lib.sh
source scripts/openbao-lib.sh
OPENBAO_EXEC=("${COMPOSE[@]}" exec -T openbao)
# shellcheck source=scripts/keycloak-lib.sh
source scripts/keycloak-lib.sh
# the HDAB's Keycloak: on this machine, and `iss` as compose.yaml fixes it
# (the address a browser uses to sign in)
KEYCLOAK_URL=http://127.0.0.1:18140
KEYCLOAK_ISSUER=http://localhost:18140
# the components whose keys are in OpenBao, by their Compose service name
# (also the name of each one's key, policy and token)
SIGNERS=(authority hdab-issuer biobank-identity lab-identity hdab-identity schuman-identity)

# step 1 needs push (1.1): stop now with a 1.0 connector image, such as
# an image named in PORTITOR_IMAGE
DEFAULT_IMAGE=$(sed -n 's/^ *image: [$]{PORTITOR_IMAGE:-\([^}]*\)}.*/\1/p' "$DIR/compose.yaml")
CONNECTOR_IMAGE=${PORTITOR_IMAGE:-$DEFAULT_IMAGE}
if [[ $CONNECTOR_IMAGE == *:1.0 || $CONNECTOR_IMAGE == *:1.0.* ]]; then
  fail "the connector image $CONNECTOR_IMAGE has no push transfers, which step 1 uses: pass a 1.1 image (README.md, \"Run it\")"
fi

# --- 1. keys, secrets, bundle, datasets ---------------------------------------

step "Write the secrets into $RUN"
# containers and volumes left by an earlier run with KEEP=1 still use the
# old keys: remove them first, so this run starts clean
"${COMPOSE[@]}" --profile apps down --volumes --remove-orphans >/dev/null 2>&1 || true
rm -rf "$RUN"
mkdir -p "$RUN/pipeline"
write_issuer_keys authority
write_issuer_keys hdab-issuer
for participant in "${PARTICIPANTS[@]}"; do write_participant_keys "$participant"; done
# the database: a test CA, its certificate and one password per component
write_database_secrets "$RUN/database" authority hdab_issuer biobank_identity biobank_connector \
  lab_identity lab_connector hdab_identity hdab_connector schuman_identity schuman_connector
# OpenBao's root token, and a file for each component's token (step 2)
openbao_prepare "$RUN/openbao" "${SIGNERS[@]}"
# the admin password of the HDAB's Keycloak, and oauth2-proxy's cookie
# secret for the console: 32 random bytes (examples/console/compose.yaml)
keycloak_prepare "$RUN/keycloak"
head -c 32 /dev/urandom >"$RUN/keycloak/console-cookie-secret"
# the object storage of the lab and of Schuman: their keys, for this run
# only; compose.yaml passes them to RustFS and, as AWS_* settings, to
# that participant's connector
LAB_S3_ACCESS_KEY=lab-$(openssl rand -hex 8)
LAB_S3_SECRET_KEY=$(openssl rand -hex 32)
SCHUMAN_S3_ACCESS_KEY=schuman-$(openssl rand -hex 8)
SCHUMAN_S3_SECRET_KEY=$(openssl rand -hex 32)
export LAB_S3_ACCESS_KEY LAB_S3_SECRET_KEY SCHUMAN_S3_ACCESS_KEY SCHUMAN_S3_SECRET_KEY
# the same, for a look at the buckets with KEEP=1 (README.md)
printf 'AWS_ENDPOINT_URL_S3=http://127.0.0.1:18114\nAWS_ACCESS_KEY_ID=%s\nAWS_SECRET_ACCESS_KEY=%s\n' \
  "$LAB_S3_ACCESS_KEY" "$LAB_S3_SECRET_KEY" >"$RUN/lab/s3.env"
printf 'AWS_ENDPOINT_URL_S3=http://127.0.0.1:18134\nAWS_ACCESS_KEY_ID=%s\nAWS_SECRET_ACCESS_KEY=%s\n' \
  "$SCHUMAN_S3_ACCESS_KEY" "$SCHUMAN_S3_SECRET_KEY" >"$RUN/schuman/s3.env"

cleanup() {
  status=$?
  if [[ $status -ne 0 ]]; then "${COMPOSE[@]}" logs --no-color --tail 30 >&2 || true; fi
  if [[ ${KEEP:-} != 1 ]]; then
    "${COMPOSE[@]}" --profile apps down --volumes --remove-orphans >/dev/null 2>&1 || true
    rm -rf "$RUN"
  fi
  exit "$status"
}
trap cleanup EXIT

step "Start OpenBao and the HDAB's Keycloak; a key, a policy and a token for each issuer and identity, and the bundle key"
chmod -R a+rX "$RUN" # OpenBao's and Keycloak's images run as their own users and read their secrets
"${COMPOSE[@]}" up -d --quiet-pull openbao keycloak
openbao_wait || fail "OpenBao did not start"
openbao_setup "$RUN/openbao" "${SIGNERS[@]}" || fail "set up OpenBao"
# Digital Lux Trust's bundle key: its own transit key, one version
openbao_bundle_key "$RUN/openbao" authority-bundle authority || fail "the bundle key in OpenBao"

step "The HDAB's Keycloak: realm hdab, with the audiences of its connector, identity and issuer"
keycloak_wait || fail "Keycloak did not start"
# the console's client may come back only to the console's callback
keycloak_realm "$RUN/keycloak" hdab hdab-connector hdab-identity hdab-issuer \
  http://localhost:18141/oauth2/callback || fail "the realm hdab"
# oauth2-proxy runs as its own user and reads the two secrets
chmod -R a+rX "$RUN/keycloak"

step "Build and sign the HealthDCAT-AP bundle with the issuer image, with the bundle key in OpenBao"
build_bundle "$AUTHORITY" authority-bundle

step "The HDAB's datasets: its pilot offer ends in $PILOT_SECONDS seconds"
PILOT_END=$(date -u -d "@$(($(date +%s) + PILOT_SECONDS))" +%Y-%m-%dT%H:%M:%SZ 2>/dev/null ||
  date -u -r "$(($(date +%s) + PILOT_SECONDS))" +%Y-%m-%dT%H:%M:%SZ) # GNU date, then BSD date
# the pilot: the same terms as the data users' offer, with an end soon
jq --arg end "$PILOT_END" '.[0].hasPolicy += [.[0].hasPolicy[0]
  | .["@id"] = "variant-carriers:offer:pilot"
  | .permission[0].constraint |= map(if .leftOperand == "dateTime" then .rightOperand = $end else . end)]' \
  "$DIR/datasets/hdab.json" >"$RUN/hdab/datasets.json"
echo "pilot offer until $PILOT_END"
# the images run as user 65532 and must read them
chmod -R a+rX "$RUN"

# --- 2. start ---------------------------------------------------------------

step "Start the data space"
# --no-recreate: Compose would make the openbao container again, and
# OpenBao in dev mode would lose the keys made above
"${COMPOSE[@]}" up -d --quiet-pull --no-recreate
wait_for "${ISSUER_MANAGEMENT[authority]}/health"
wait_for "${ISSUER_MANAGEMENT[hdab-issuer]}/health"
for participant in "${PARTICIPANTS[@]}"; do
  wait_for "${IDENTITY_MANAGEMENT[$participant]}/health"
  wait_for "${MANAGEMENT[$participant]}/health"
done

# --- 3. the credentials -------------------------------------------------------

member() { # role [processing]
  jq -nc --arg m "$MEMBER_OF" --arg role "$1" --arg p "${2-}" \
    '{memberOf: $m, role: $role} + (if $p == "" then {} else {processing: $p} end)'
}

step "Digital Lux Trust registers the four participants with their claims"
register authority biobank "$(member data-holder)"
register authority lab "$(member data-user eu)"
register authority hdab "$(member health-data-access-body)"
register authority schuman "$(member data-user)"

step "Each identity asks Digital Lux Trust for its credentials"
request_credentials biobank "$AUTHORITY" membership-vc20
request_credentials lab "$AUTHORITY" membership-vc20 data-processor-vc20
request_credentials hdab "$AUTHORITY" membership-vc20
request_credentials schuman "$AUTHORITY" membership-vc20
echo "the lab holds a MembershipCredential and a DataProcessorCredential; the others a MembershipCredential"

# --- 4. the steps -------------------------------------------------------------

export DIR RUN PILOT_END KEYCLOAK_URL KEYCLOAK_ISSUER
"$DIR/steps.sh"

# --- 5. the operator console --------------------------------------------------

"$DIR/console-check.sh"
