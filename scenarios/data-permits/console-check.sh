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

CONSOLE=http://localhost:18141
BIOBANK=http://biobank:8080/$DSP
BIOBANK_ID=$(participant_did biobank)
GENOTYPES=https://biobank.health-lu.example/datasets/genotypes
JARS=$(mktemp -d)
trap 'rm -rf "$JARS"' EXIT

sign_in() { # user: signs in through oauth2-proxy and Keycloak's login form; the session is in JARS/user
  local user=$1 jar=$JARS/$1 page action
  # oauth2-proxy sends the browser to Keycloak (code flow with PKCE), whose
  # answer is its login form
  page=$(curl -sS -L -c "$jar" -b "$jar" "$CONSOLE/oauth2/start?rd=/") || fail "$user: start the sign-in"
  action=$(grep -o 'id="kc-form-login"[^>]*action="[^"]*"' <<<"$page" | sed 's/.*action="\([^"]*\)".*/\1/; s/&amp;/\&/g')
  [[ -n $action ]] || action=$(grep -o 'action="[^"]*login-actions/authenticate[^"]*"' <<<"$page" | head -1 | sed 's/action="\([^"]*\)"/\1/; s/&amp;/\&/g')
  [[ -n $action ]] || fail "$user: no login form at Keycloak"
  # the form, then Keycloak's redirect to /oauth2/callback, then oauth2-proxy's
  # redirect to the console with the session cookie
  curl -sS -L -o /dev/null -c "$jar" -b "$jar" --data-urlencode "username=$user" \
    --data-urlencode "password@$RUN/keycloak/schuman/$user.password" --data-urlencode credentialId= \
    "$action" || fail "$user: sign in"
  grep -q '__Host-portitor-console' "$jar" || fail "$user: no session cookie from oauth2-proxy"
  echo "$user signed in through oauth2-proxy"
}

as() { # user method path [body]: a call of the console's pages, with that user's session; prints status and body
  local user=$1 method=$2 path=$3 body=${4:-}
  local args=(-sS -b "$JARS/$user" -X "$method" -H 'X-Portitor-Console: 1' -H 'Accept: application/json'
    -w '\n%{http_code}')
  if [[ -n $body ]]; then args+=(-H 'Content-Type: application/json' --data-binary "$body"); fi
  curl "${args[@]}" "$CONSOLE$path"
}

status_of() { tail -n 1 <<<"$1"; }
body_of() { sed '$d' <<<"$1"; }

expect_status() { # what answer status
  [[ $(status_of "$2") == "$3" ]] || fail "$1: HTTP $(status_of "$2"), expected $3: $(body_of "$2")"
  echo "$1: HTTP $3"
}

until_console_state() { # user path states(regex): the record once in one of them
  local answer
  for _ in $(seq 1 60); do
    answer=$(as "$1" GET "$2")
    if [[ $(status_of "$answer") == 200 && $(body_of "$answer" | jq -r .state) =~ ^($3)$ ]]; then
      body_of "$answer"
      return 0
    fi
    sleep 0.5
  done
  fail "$2 never reached $3: $(body_of "$answer")"
}

# --- 1 ------------------------------------------------------------------------

step "Console 1. Without a session: the page sends the browser to sign in, a call gets 401"
location=$(curl -sS -o /dev/null -D - "$CONSOLE/" | tr -d '\r' | grep -i '^location:' || true)
[[ $location == *"localhost:18150"* || $location == *"/oauth2/"* ]] || fail "the console did not send an unknown browser to sign in: $location"
answer=$(curl -sS -w '\n%{http_code}' -H 'X-Portitor-Console: 1' "$CONSOLE/api/connector/v1/transfers")
expect_status "a call without a session" "$answer" 401

# --- 2 ------------------------------------------------------------------------

step "Console 2. operator negotiates and transfers through the console"
sign_in operator
curl -sS -D - -o /dev/null -b "$JARS/operator" "$CONSOLE/" | tr -d '\r' |
  grep -qi "^content-security-policy: default-src 'none'; script-src 'self'" || fail "no Content Security Policy on the page"
echo "the page has its Content Security Policy"
session=$(as operator GET /console/session)
expect_status "operator's session" "$session" 200
claims=$(body_of "$session" | jq -r .claims | tr '_-' '/+')
while (($(printf '%s' "$claims" | wc -c) % 4)); do claims+='='; done
scope=$(printf '%s' "$claims" | base64 -d | jq -r .scope)
echo "operator's scopes, as the page reads them: $scope"
[[ " $scope " == *" management-api:write "* && " $scope " == *" management-api:edrs:read "* ]] ||
  fail "operator lacks management-api:write or management-api:edrs:read"

answer=$(as operator POST /api/connector/v1/catalog/request \
  "$(jq -nc --arg a "$BIOBANK" --arg id "$BIOBANK_ID" '{counterPartyAddress: $a, counterPartyId: $id,
    protocol: "dataspace-protocol-http:2025-1"}')")
expect_status "operator reads Lux Biobank's catalog" "$answer" 200
OFFER=$(body_of "$answer" | jq -ce --arg d "$GENOTYPES" '.dataset[] | select(.["@id"] == $d) | .hasPolicy[]
  | select(.["@id"] == "genotypes:offer:permit-P-2026-002")') || fail "no offer for P-2026-002 in the catalog"
answer=$(as operator POST /api/connector/v1/negotiations \
  "$(jq -nc --arg a "$BIOBANK" --arg id "$BIOBANK_ID" --arg d "$GENOTYPES" --argjson o "$OFFER" \
    '{counterPartyAddress: $a, counterPartyId: $id, datasetId: $d, offer: $o}')")
expect_status "operator starts a negotiation" "$answer" 201
pid=$(body_of "$answer" | jq -r .consumerPid)
view=$(until_console_state operator "/api/connector/v1/negotiations/$pid" 'FINALIZED|TERMINATED')
[[ $(jq -r .state <<<"$view") == FINALIZED ]] || fail "the negotiation ended $(jq -c . <<<"$view")"
AGREEMENT=$(jq -r '.agreement["@id"]' <<<"$view")
echo "agreement $AGREEMENT"
answer=$(as operator POST /api/connector/v1/transfers "$(jq -nc --arg a "$AGREEMENT" '{agreementId: $a}')")
expect_status "operator starts a transfer" "$answer" 201
TRANSFER=$(body_of "$answer" | jq -r .consumerPid)
view=$(until_console_state operator "/api/connector/v1/transfers/$TRANSFER" 'STARTED|TERMINATED')
[[ $(jq -r .state <<<"$view") == STARTED ]] || fail "the transfer ended $(jq -c . <<<"$view")"
jq -e '.dataAddress.endpoint' <<<"$view" >/dev/null || fail "operator sees no data address"
echo "operator sees the data address: $(jq -r .dataAddress.endpoint <<<"$view")"

# --- 3 ------------------------------------------------------------------------

step "Console 3. reader sees the transfer without its data address, and may not act"
sign_in reader
answer=$(as reader GET "/api/connector/v1/transfers/$TRANSFER")
expect_status "reader reads the transfer" "$answer" 200
body_of "$answer" | jq -e 'has("dataAddress") | not' >/dev/null || fail "reader sees the data address"
echo "reader sees it $(body_of "$answer" | jq -r .state), without dataAddress"
answer=$(as reader POST "/api/connector/v1/transfers/$TRANSFER/completion")
expect_status "reader tries to complete it" "$answer" 403
body_of "$answer" | jq -e '.detail | contains("management-api:write")' >/dev/null ||
  fail "the 403 does not name the scope: $(body_of "$answer")"
echo "reason shown: $(body_of "$answer" | jq -r .detail)"
answer=$(as reader POST /api/identity/v1/credential-requests '{"issuerDid": "did:web:hdab-issuer%3A8070"}')
expect_status "reader tries to ask for a credential" "$answer" 403
echo "reason shown: $(body_of "$answer" | jq -r .detail)"

# --- 4 ------------------------------------------------------------------------

step "Console 4. operator completes the transfer"
answer=$(as operator POST "/api/connector/v1/transfers/$TRANSFER/completion")
expect_status "operator completes it" "$answer" 202
until_console_state operator "/api/connector/v1/transfers/$TRANSFER" COMPLETED >/dev/null
echo "transfer $TRANSFER COMPLETED"

step "Console done: each person acted with their own token and scopes; nginx held no key"
