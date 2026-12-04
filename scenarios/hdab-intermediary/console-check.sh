#!/usr/bin/env bash
# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
#
# The console part of the hdab-intermediary scenario (README.md, "The
# operator console"), run by run.sh after steps.sh. It goes the way a
# browser goes (scripts/console-lib.sh): the HDAB's people sign in at the
# HDAB's Keycloak through oauth2-proxy and call the HDAB's connector,
# identity and issuer through the console's nginx. No API key is used.
#
# 1. Without a session the page sends the browser to sign in, and a call
#    gets 401.
# 2. "operator" sees what steps.sh left: the HDAB's transfers (as a
#    consumer of Lux Biobank; all completed by now, so no data address
#    shows, which data-permits checks) and the transfers it provides, its
#    credentials and the issuer's participants. It
#    registers a participant at the HDAB's issuer and removes it again,
#    a DID with "%3A" in the path.
# 3. "reader" reads a transfer, and gets 403 with the scope it lacks
#    when it tries to register a participant.
#
# Environment (set by run.sh):
#   DIR   scenarios/hdab-intermediary
#   RUN   its run/ folder; the passwords are in RUN/keycloak/hdab/

set -euo pipefail
# shellcheck source=scripts/require-bash.sh
source "$(dirname "$0")/../../scripts/require-bash.sh"

: "${DIR:?}" "${RUN:?}"
# shellcheck source=scripts/scenario-lib.sh
source scripts/scenario-lib.sh
# shellcheck source=scripts/console-lib.sh
source scripts/console-lib.sh

CONSOLE_URL=http://localhost:18141
CONSOLE_PASSWORDS=$RUN/keycloak/hdab
CONSOLE_JARS=$(mktemp -d)
trap 'rm -rf "$CONSOLE_JARS"' EXIT
VISITOR=did:web:console-visitor.example%3A8443

step "Console 1. Without a session: the page sends the browser to sign in, a call gets 401"
console_unsigned_check

step "Console 2. The HDAB's operator reads its connector, identity and issuer through the console"
console_sign_in operator
console_title_check operator HDAB
echo "operator's scopes, as the page reads them: $(console_scope operator)"
answer=$(console_call operator GET /api/connector/v1/transfers)
console_expect "operator: the transfers page" "$answer" 200
echo "  $(console_body "$answer" | jq -c '[.transfers[].state]') on the first page"
TRANSFER=$(console_body "$answer" | jq -er '.transfers[0].consumerPid') ||
  fail "no transfer of the HDAB in the list: $(console_body "$answer" | head -c 300)"
answer=$(console_call operator GET "/api/connector/v1/transfers/$TRANSFER")
console_expect "operator: transfer $TRANSFER" "$answer" 200
answer=$(console_call operator GET /api/connector/v1/provided-transfers)
console_expect "operator: the transfers the HDAB provides" "$answer" 200
echo "  $(console_body "$answer" | jq '.transfers | length') provided transfers on the first page"
answer=$(console_call operator GET /api/identity/v1/credentials)
console_expect "operator: the identity's credentials" "$answer" 200
echo "  $(console_body "$answer" | jq length) credentials"
answer=$(console_call operator GET /api/issuer/v1/participants)
console_expect "operator: the issuer's participants" "$answer" 200
echo "  $(console_body "$answer" | jq length) participants"
CLAIMS=$(jq -nc '{permitId: "P-2026-900", purpose: "https://w3id.org/dpv/legal/eu/ehds#HealthcareScientificResearch"}')
answer=$(console_call operator POST /api/issuer/v1/participants \
  "$(jq -nc --arg did "$VISITOR" --argjson claims "$CLAIMS" '{did: $did, claims: $claims}')")
[[ $(console_status "$answer") =~ ^20[01]$ ]] ||
  fail "operator: register $VISITOR: HTTP $(console_status "$answer"): $(console_body "$answer")"
echo "operator registers $VISITOR at the HDAB's issuer: HTTP $(console_status "$answer")"
answer=$(console_call operator DELETE "/api/issuer/v1/participants/$(uri "$VISITOR")")
[[ $(console_status "$answer") =~ ^20[0-4]$ ]] ||
  fail "operator: remove $VISITOR: HTTP $(console_status "$answer"): $(console_body "$answer")"
echo "operator removes it again, the DID encoded in the path: HTTP $(console_status "$answer")"

step "Console 3. The HDAB's reader reads and may not write"
console_sign_in reader
answer=$(console_call reader GET "/api/connector/v1/transfers/$TRANSFER")
console_expect "reader: transfer $TRANSFER" "$answer" 200
answer=$(console_call reader POST /api/issuer/v1/participants \
  "$(jq -nc --arg did "$VISITOR" --argjson claims "$CLAIMS" '{did: $did, claims: $claims}')")
console_expect "reader tries to register a participant" "$answer" 403
console_body "$answer" | jq -e '.detail | contains("issuer-admin-api:write")' >/dev/null ||
  fail "the 403 does not name the scope: $(console_body "$answer")"
echo "reason shown: $(console_body "$answer" | jq -r .detail)"

step "Console done: the HDAB's people acted with their own tokens and scopes; nginx held no key"
