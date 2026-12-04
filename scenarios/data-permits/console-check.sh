#!/usr/bin/env bash
# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
#
# The console part of the data-permits scenario (README.md, "The
# operator console"), run by run.sh after steps.sh when CONSOLE=1. It
# goes the way a browser goes, with curl and a cookie jar: it signs in at
# Schuman's Keycloak through oauth2-proxy and makes the calls the
# console's pages make (console/js/), through the console's nginx, with
# the header X-Portitor-Console. No API key is used here.
#
# 1. Without a session the page sends the browser to sign in, and a call
#    gets 401.
# 2. "operator" (write scopes and management-api:edrs:read) gets the page
#    with its Content Security Policy, reads Lux
#    Biobank's catalog, negotiates the offer for P-2026-002 and starts a
#    transfer: the transfer shows its data address.
# 3. "reader" (read scopes) sees the same transfer without a data
#    address, and gets 403 with the scope it lacks when it tries to
#    complete it, or to ask for a credential.
# 4. "operator" completes the transfer.
#
# Environment (set by run.sh):
#   DIR   scenarios/data-permits
#   RUN   its run/ folder; the passwords are in RUN/keycloak/schuman/

set -euo pipefail
# shellcheck source=scripts/require-bash.sh
source "$(dirname "$0")/../../scripts/require-bash.sh"

: "${DIR:?}" "${RUN:?}"
# shellcheck source=scripts/scenario-lib.sh
source scripts/scenario-lib.sh

# shellcheck source=scripts/console-lib.sh
source scripts/console-lib.sh

CONSOLE_URL=http://localhost:18141
CONSOLE_PASSWORDS=$RUN/keycloak/schuman
BIOBANK=http://biobank:8080/$DSP
BIOBANK_ID=$(participant_did biobank)
GENOTYPES=https://biobank.health-lu.example/datasets/genotypes
CONSOLE_JARS=$(mktemp -d)
trap 'rm -rf "$CONSOLE_JARS"' EXIT

until_console_state() { # user path states(regex): the record once in one of them
  local answer
  for _ in $(seq 1 60); do
    answer=$(console_call "$1" GET "$2")
    if [[ $(console_status "$answer") == 200 && $(console_body "$answer" | jq -r .state) =~ ^($3)$ ]]; then
      console_body "$answer"
      return 0
    fi
    sleep 0.5
  done
  fail "$2 never reached $3: $(console_body "$answer")"
}

# --- 1 ------------------------------------------------------------------------

step "Console 1. Without a session: the page sends the browser to sign in, a call gets 401"
console_unsigned_check

# --- 2 ------------------------------------------------------------------------

step "Console 2. operator negotiates and transfers through the console"
console_sign_in operator
console_title_check operator "Schuman Clinical Research"
headers=$(curl -sS -D - -o /dev/null -b "$CONSOLE_JARS/operator" "$CONSOLE_URL/" | tr -d '\r')
grep -qi "^content-security-policy: default-src 'none'; script-src 'self'" <<<"$headers" ||
  fail "no Content Security Policy on the page"
echo "the page has its Content Security Policy"
scope=$(console_scope operator)
echo "operator's scopes, as the page reads them: $scope"
[[ " $scope " == *" management-api:write "* && " $scope " == *" management-api:edrs:read "* ]] ||
  fail "operator lacks management-api:write or management-api:edrs:read"

answer=$(console_call operator POST /api/connector/v1/catalog/request \
  "$(jq -nc --arg a "$BIOBANK" --arg id "$BIOBANK_ID" '{counterPartyAddress: $a, counterPartyId: $id,
    protocol: "dataspace-protocol-http:2025-1"}')")
console_expect "operator reads Lux Biobank's catalog" "$answer" 200
OFFER=$(console_body "$answer" | jq -ce --arg d "$GENOTYPES" '.dataset[] | select(.["@id"] == $d) | .hasPolicy[]
  | select(.["@id"] == "genotypes:offer:permit-P-2026-002")') || fail "no offer for P-2026-002 in the catalog"
answer=$(console_call operator POST /api/connector/v1/negotiations \
  "$(jq -nc --arg a "$BIOBANK" --arg id "$BIOBANK_ID" --arg d "$GENOTYPES" --argjson o "$OFFER" \
    '{counterPartyAddress: $a, counterPartyId: $id, datasetId: $d, offer: $o}')")
console_expect "operator starts a negotiation" "$answer" 201
pid=$(console_body "$answer" | jq -r .consumerPid)
view=$(until_console_state operator "/api/connector/v1/negotiations/$pid" 'FINALIZED|TERMINATED')
[[ $(jq -r .state <<<"$view") == FINALIZED ]] || fail "the negotiation ended $(jq -c . <<<"$view")"
AGREEMENT=$(jq -r '.agreement["@id"]' <<<"$view")
echo "agreement $AGREEMENT"
answer=$(console_call operator POST /api/connector/v1/transfers "$(jq -nc --arg a "$AGREEMENT" '{agreementId: $a}')")
console_expect "operator starts a transfer" "$answer" 201
TRANSFER=$(console_body "$answer" | jq -r .consumerPid)
view=$(until_console_state operator "/api/connector/v1/transfers/$TRANSFER" 'STARTED|TERMINATED')
[[ $(jq -r .state <<<"$view") == STARTED ]] || fail "the transfer ended $(jq -c . <<<"$view")"
jq -e '.dataAddress.endpoint' <<<"$view" >/dev/null || fail "operator sees no data address"
echo "operator sees the data address: $(jq -r .dataAddress.endpoint <<<"$view")"

# --- 3 ------------------------------------------------------------------------

step "Console 3. reader sees the transfer without its data address, and may not act"
console_sign_in reader
answer=$(console_call reader GET "/api/connector/v1/transfers/$TRANSFER")
console_expect "reader reads the transfer" "$answer" 200
console_body "$answer" | jq -e 'has("dataAddress") | not' >/dev/null || fail "reader sees the data address"
echo "reader sees it $(console_body "$answer" | jq -r .state), without dataAddress"
answer=$(console_call reader POST "/api/connector/v1/transfers/$TRANSFER/completion")
console_expect "reader tries to complete it" "$answer" 403
console_body "$answer" | jq -e '.detail | contains("management-api:write")' >/dev/null ||
  fail "the 403 does not name the scope: $(console_body "$answer")"
echo "reason shown: $(console_body "$answer" | jq -r .detail)"
answer=$(console_call reader POST /api/identity/v1/credential-requests '{"issuerDid": "did:web:hdab-issuer%3A8070"}')
console_expect "reader tries to ask for a credential" "$answer" 403
echo "reason shown: $(console_body "$answer" | jq -r .detail)"

# --- 4 ------------------------------------------------------------------------

step "Console 4. operator completes the transfer"
answer=$(console_call operator POST "/api/connector/v1/transfers/$TRANSFER/completion")
console_expect "operator completes it" "$answer" 202
until_console_state operator "/api/connector/v1/transfers/$TRANSFER" COMPLETED >/dev/null
echo "transfer $TRANSFER COMPLETED"

step "Console done: each person acted with their own token and scopes; nginx held no key"
