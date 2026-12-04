#!/usr/bin/env bash
# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
#
# The data-permits scenario (README.md) in Docker Compose (compose.yaml):
# Digital Lux Trust, the HDAB's issuer, Lux Biobank and Schuman Clinical
# Research. Starts them, runs the steps (steps.sh) from this machine, then
# removes everything, volumes included.
#
#  1. Secrets, in run/ (OpenBao's root token in run/openbao/); the
#     HealthDCAT-AP bundle, built and signed with the issuer image
#     (scripts/demo-bundle.sh) into run/authority/bundle/.
#  2. Docker Compose up: OpenBao first, then a signing key, a policy and
#     a token for each issuer and identity, and the authority's bundle key
#     (scripts/openbao-lib.sh), which signs the bundle of step 1; then the
#     rest.
#  3. The authority registers the two participants; each identity asks
#     it for its MembershipCredential.
#  4. steps.sh.
#  5. With CONSOLE=1 (1.7, ADR 0035): Schuman's operator console. Keycloak
#     starts before the rest (scripts/keycloak-lib.sh, realm "schuman"),
#     Schuman's connector and identity take its access tokens, and
#     console-check.sh signs in as "operator" and "reader" through
#     oauth2-proxy and acts through the console.
#
# Usage: scenarios/data-permits/run.sh [connector image [identity image [issuer image [console image]]]]
#   Without images it uses the compose file's defaults (the release images).
# Environment:
#   KEEP=1            leave the containers running, and run/, at the end
#   CONSOLE=1         also the operator console (needs 1.7 images)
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
DIR=scenarios/data-permits
RUN=$DIR/run
COMPOSE=("${ENGINE_COMPOSE[@]}" -f "$DIR/compose.yaml")
# every profile, to stop and remove everything
ALL_PROFILES=(--profile apps --profile console)

# who is who (compose.yaml)
AUTHORITY=did:web:authority%3A8070
MEMBER_OF="Lux health data space"
PARTICIPANTS=(biobank schuman)
declare -A ISSUER_MANAGEMENT=([authority]=http://127.0.0.1:18071 [hdab-issuer]=http://127.0.0.1:18125)
declare -A IDENTITY_MANAGEMENT=([biobank]=http://127.0.0.1:18103 [schuman]=http://127.0.0.1:18133)
declare -A MANAGEMENT=([biobank]=http://127.0.0.1:18101 [schuman]=http://127.0.0.1:18131)
# shellcheck source=scripts/scenario-lib.sh
source scripts/scenario-lib.sh
# shellcheck source=scripts/demo-database.sh
source scripts/demo-database.sh # write_database_secrets
# shellcheck source=scripts/openbao-lib.sh
source scripts/openbao-lib.sh
OPENBAO_EXEC=("${COMPOSE[@]}" exec -T openbao)
# the components whose keys are in OpenBao, by their Compose service name
# (also the name of each one's key, policy and token)
SIGNERS=(authority hdab-issuer biobank-identity schuman-identity)

# Schuman's Keycloak (CONSOLE=1): the browser and this machine reach it at
# localhost:18150, which is also its `iss`; the containers at keycloak:8080
# shellcheck source=scripts/keycloak-lib.sh
source scripts/keycloak-lib.sh
export KEYCLOAK_IMAGE
KEYCLOAK_URL=http://localhost:18150
KEYCLOAK_ISSUER=http://localhost:18150
if [[ ${CONSOLE:-} == 1 ]]; then
  export SCHUMAN_OAUTH2_ISSUER SCHUMAN_OAUTH2_JWKS_URL SCHUMAN_CONNECTOR_AUDIENCE SCHUMAN_IDENTITY_AUDIENCE
  SCHUMAN_OAUTH2_ISSUER=$(keycloak_issuer schuman)
  SCHUMAN_OAUTH2_JWKS_URL=$(keycloak_jwks_url schuman http://keycloak:8080)
  SCHUMAN_CONNECTOR_AUDIENCE=schuman-connector
  SCHUMAN_IDENTITY_AUDIENCE=schuman-identity
fi

# --- 1. keys, secrets, bundle -------------------------------------------------

step "Write the secrets into $RUN"
# containers and volumes left by an earlier run with KEEP=1 still use the
# old keys: remove them first, so this run starts clean
"${COMPOSE[@]}" "${ALL_PROFILES[@]}" down --volumes --remove-orphans >/dev/null 2>&1 || true
rm -rf "$RUN"
write_issuer_keys authority
write_issuer_keys hdab-issuer
for participant in "${PARTICIPANTS[@]}"; do write_participant_keys "$participant"; done
# the database: a test CA, its certificate and one password per component
write_database_secrets "$RUN/database" authority hdab_issuer biobank_identity biobank_connector \
  schuman_identity schuman_connector
# OpenBao's root token, and a file for each component's token (step 2)
openbao_prepare "$RUN/openbao" "${SIGNERS[@]}"

cleanup() {
  status=$?
  if [[ $status -ne 0 ]]; then "${COMPOSE[@]}" logs --no-color --tail 30 >&2 || true; fi
  if [[ ${KEEP:-} != 1 ]]; then
    "${COMPOSE[@]}" "${ALL_PROFILES[@]}" down --volumes --remove-orphans >/dev/null 2>&1 || true
    rm -rf "$RUN"
  fi
  exit "$status"
}
trap cleanup EXIT

step "Start OpenBao; a key, a policy and a token for each issuer and identity, and the bundle key"
chmod -R a+rX "$RUN" # OpenBao's image runs as its own user and reads the root token
"${COMPOSE[@]}" up -d --quiet-pull openbao
openbao_wait || fail "OpenBao did not start"
openbao_setup "$RUN/openbao" "${SIGNERS[@]}" || fail "set up OpenBao"
# Digital Lux Trust's bundle key: its own transit key, one version
openbao_bundle_key "$RUN/openbao" authority-bundle authority || fail "the bundle key in OpenBao"

step "Build and sign the HealthDCAT-AP bundle with the issuer image, with the bundle key in OpenBao"
build_bundle "$AUTHORITY" authority-bundle

# the images run as user 65532 and must read them
chmod -R a+rX "$RUN"

# --- 2. start ---------------------------------------------------------------

UP=("${COMPOSE[@]}")
if [[ ${CONSOLE:-} == 1 ]]; then
  step "Start Schuman's Keycloak; realm schuman with the people operator and reader"
  keycloak_prepare "$RUN/keycloak"
  # oauth2-proxy's cookie secret: 32 random bytes (examples/console/compose.yaml)
  head -c 32 /dev/urandom >"$RUN/keycloak/console-cookie-secret"
  "${COMPOSE[@]}" --profile console up -d --quiet-pull keycloak
  keycloak_wait || fail "Keycloak did not start"
  # the console's client may come back only to the console's callback
  keycloak_realm "$RUN/keycloak" schuman "$SCHUMAN_CONNECTOR_AUDIENCE" "$SCHUMAN_IDENTITY_AUDIENCE" \
    schuman-issuer http://localhost:18141/oauth2/callback || fail "the Keycloak realm"
  # oauth2-proxy runs as its own user and reads the two secrets
  chmod -R a+rX "$RUN/keycloak"
  UP+=(--profile console)
fi

step "Start the data space"
# --no-recreate: Compose would make the openbao container again, and
# OpenBao in dev mode would lose the keys made above
"${UP[@]}" up -d --quiet-pull --no-recreate
wait_for "${ISSUER_MANAGEMENT[authority]}/health"
wait_for "${ISSUER_MANAGEMENT[hdab-issuer]}/health"
for participant in "${PARTICIPANTS[@]}"; do
  wait_for "${IDENTITY_MANAGEMENT[$participant]}/health"
  wait_for "${MANAGEMENT[$participant]}/health"
done

# --- 3. the credentials -------------------------------------------------------

member() { # role
  jq -nc --arg m "$MEMBER_OF" --arg role "$1" '{memberOf: $m, role: $role}'
}

step "Digital Lux Trust registers the two participants with their claims"
register authority biobank "$(member data-holder)"
register authority schuman "$(member data-user)"

step "Each identity asks Digital Lux Trust for its MembershipCredential"
request_credentials biobank "$AUTHORITY" membership-vc20
request_credentials schuman "$AUTHORITY" membership-vc20

# --- 4. the steps -------------------------------------------------------------

export DIR RUN
"$DIR/steps.sh"

# --- 5. the operator console --------------------------------------------------

if [[ ${CONSOLE:-} == 1 ]]; then
  "$DIR/console-check.sh"
fi
