#!/usr/bin/env bash
# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
#
# A manual test (docs/TESTING.md, "Two data spaces"): one organisation in
# two data spaces, with one connector per data space (ADR 0024, option
# (a); docs/DEPLOYING.md, "Two data spaces"). Everything runs on this
# machine, over plain HTTP.
#
# Each data space has its own portitor-issuer (A and B) and one consumer
# (an identity and a connector) that trusts only that issuer. The
# organisation offers examples/datasets.json in both, with one connector
# per data space; each connector has its own database and trusts only its
# data space's issuer.
#
#   scenarios/two-data-spaces/run.sh shared     the two connectors share one
#                                         identity: one DID, with a
#                                         membership credential of each
#                                         issuer
#   scenarios/two-data-spaces/run.sh separate   one identity, and so one DID,
#                                         per data space
#
# Checks, in both modes:
#  1. In each data space the consumer reads the catalog, agrees a
#     contract, starts a transfer and fetches the data.
#  2. Across data spaces the consumer of A is refused by the
#     organisation's connector for B (HTTP 401), and the other way round.
#  3. People and scripts call the management APIs with access tokens of
#     their organisation's Keycloak (ADR 0034): an operator's token
#     writes and sees the transfer's dataAddress; a reader's token reads,
#     gets 403 on a write and sees no dataAddress; the API key still
#     works; another organisation's token gets 401; the audit line names
#     the token's iss and sub.
#  4. Each of these three organisations has its operator console (ADR
#     0035): oauth2-proxy in front of the portitor-console image. The
#     operator and the reader sign in through it and act with their own
#     tokens (scripts/console-lib.sh).
#  5. shared only: prints what a verifier of data space A receives when it
#     asks the shared identity for MembershipCredential: both membership
#     credentials. This is the disclosure ADR 0024 names.
#
# The issuers and identities sign with keys in OpenBao (ADR 0033): one
# OpenBao container in dev mode, a demo setup (in memory, unsealed, plain
# HTTP, on 127.0.0.1:19800), with a key, a policy and a token per
# component (scripts/openbao-lib.sh). Production: docs/DEPLOYING.md, "Key
# in OpenBao".
#
# Keycloak (start-dev, on 127.0.0.1:19880) is the identity provider of
# three organisations, one realm each (examples/keycloak/realm.json,
# scripts/keycloak-lib.sh): consumer-a (consumer A's connector and
# identity), organisation (the organisation's connectors and identities)
# and authority-a (issuer A). The other components take the API key only.
# Production: docs/DEPLOYING.md, "Users and roles". Its `iss` uses
# localhost (KC_HOSTNAME), the address a browser uses to sign in.
#
# The consoles: the components run on this machine, on 127.0.0.1, so the
# console's two containers use the host's network (Linux only). The
# image's nginx gets a copy of console/image/nginx.conf that listens on
# 127.0.0.1 and a port of its own instead of 8080. In a browser:
#   consumer A     http://localhost:19881  (its connector and identity)
#   organisation   http://localhost:19883  (its connector and identity for data space A)
#   authority A    http://localhost:19885  (issuer A)
# PORTITOR_CONSOLE_IMAGE picks another console image (default: the
# release image).
#
# Builds the debug binaries. Needs curl, jq, openssl, python3 and Docker
# or Podman (for OpenBao and Keycloak; CONTAINER_ENGINE as in the other
# scenarios).
# KEEP=1 keeps the logs and, at the end, keeps everything running until
# you press Enter, to try the consoles (README.md). Exits non-zero if a
# check fails. Not run by CI.
# PORTITOR_TEST_DATABASE_URL (a PostgreSQL server whose user may create
# databases, as for the store tests; needs psql): each component gets a
# database of its own there, dropped at the end (scripts/test-databases.sh).
# Without it, each keeps a SQLite file.

set -euo pipefail
# shellcheck source=scripts/require-bash.sh
source "$(dirname "$0")/../../scripts/require-bash.sh"
cd "$(dirname "$0")/../.."
MODE=${1:-}
if [[ $MODE != shared && $MODE != separate ]]; then
  echo "usage: scenarios/two-data-spaces/run.sh shared|separate" >&2
  exit 2
fi
cargo build --quiet -p portitor-connector -p portitor-identity -p portitor-issuer
BIN=${CARGO_TARGET_DIR:-target}/debug
WORK=$(mktemp -d)
PIDS=()
# shellcheck source=scripts/container-engine.sh
source scripts/container-engine.sh # ENGINE: docker or podman
# shellcheck source=scripts/openbao-lib.sh
source scripts/openbao-lib.sh
OPENBAO_IMAGE=quay.io/openbao/openbao:2.7.3@sha256:ba4b133eb9586630024e71a617e66f37f29cc3534cdd46a6233e098ceded8dc9
OPENBAO_CONTAINER=portitor-two-data-spaces-openbao
OPENBAO_EXEC=("${ENGINE[@]}" exec -i "$OPENBAO_CONTAINER")
OPENBAO=http://127.0.0.1:19800
# shellcheck source=scripts/keycloak-lib.sh
source scripts/keycloak-lib.sh
KEYCLOAK_CONTAINER=portitor-two-data-spaces-keycloak
KEYCLOAK_URL=http://127.0.0.1:19880
# `iss`, and where a browser signs in (KC_HOSTNAME of keycloak_run)
KEYCLOAK_ISSUER=http://localhost:19880
# shellcheck source=scripts/console-lib.sh
source scripts/console-lib.sh
CONSOLE_IMAGE=${PORTITOR_CONSOLE_IMAGE:-ghcr.io/brunopacheco1/portitor-console:1.7.0}
OAUTH2_PROXY_IMAGE=quay.io/oauth2-proxy/oauth2-proxy:v7.15.6@sha256:c3415e8660af553f5e18f5d90db050614c02493c0ac6260ac59442f6d9b12048
CONSOLES=() # the console containers, removed at the end
# shellcheck source=scripts/test-databases.sh
source scripts/test-databases.sh # database_for: PostgreSQL with PORTITOR_TEST_DATABASE_URL, else SQLite
cleanup() {
  for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null || true; done
  wait 2>/dev/null || true
  "${ENGINE[@]}" rm -f "$OPENBAO_CONTAINER" "$KEYCLOAK_CONTAINER" "${CONSOLES[@]}" >/dev/null 2>&1 || true
  test_databases_drop
  if [[ ${KEEP:-} == 1 ]]; then echo "logs kept in $WORK"; else rm -rf "$WORK"; fi
}
trap cleanup EXIT
step() { printf '\n== %s\n' "$*"; }
fail() {
  printf 'FAILED: %s\n' "$*" >&2
  for log in "$WORK"/*.log; do printf -- '--- %s\n' "$log" >&2; tail -8 "$log" >&2; done
  exit 1
}
wait_for() { # url
  local url=$1
  for _ in $(seq 1 100); do curl -sf "$url" >/dev/null && return 0; sleep 0.2; done
  fail "$url did not answer"
}
did_web() { # address
  local address=$1
  echo "did:web:${address/:/%3A}"
}
JSON=(-H 'content-type: application/json')
# The PORTITOR_OAUTH2_* settings of a component, into OAUTH2: its
# organisation's realm and its own audience. Empty for the components
# that take the API key only.
oauth2_for() { # component-name
  local realm audience
  case $1 in
    consumer-a) realm=consumer-a audience=consumer-a-connector ;;
    consumer-a-id) realm=consumer-a audience=consumer-a-identity ;;
    org-a | org-b) realm=organisation audience=organisation-connector ;;
    org-id | org-id-a | org-id-b) realm=organisation audience=organisation-identity ;;
    issuer-a) realm=authority-a audience=issuer-a ;;
    *)
      OAUTH2=()
      return 0
      ;;
  esac
  OAUTH2=(PORTITOR_OAUTH2_ISSUER="$(keycloak_issuer "$realm")"
    PORTITOR_OAUTH2_JWKS_URL="$(keycloak_jwks_url "$realm")" PORTITOR_OAUTH2_AUDIENCE="$audience")
}

DATA=127.0.0.1:19070
ISSUER_A=127.0.0.1:19100; ISSUER_B=127.0.0.1:19200
DID_A=$(did_web $ISSUER_A); DID_B=$(did_web $ISSUER_B)

start_issuer() { # name address management-address
  local name=$1 address=$2 management=$3
  local dir=$WORK/$name
  mkdir -p "$dir"
  openssl rand -hex 32 >"$dir/management.key"
  database_for "$name" "$dir/issuer.db" || fail "the database of $name"
  openbao_component_key "$WORK/openbao" "$name" >/dev/null || fail "the key of $name in OpenBao"
  oauth2_for "$name"
  env PORTITOR_PARTICIPANT_ID="$(did_web "$address")" PORTITOR_BIND="$address" "${OAUTH2[@]}" \
    PORTITOR_ISSUER_SERVICE_URL="http://$address/issuer" "${OPENBAO_SETTINGS[@]}" \
    PORTITOR_OPENBAO_TOKEN_FILE="$WORK/openbao/$name.token" PORTITOR_OPENBAO_KEY="$name" \
    PORTITOR_ISSUER_CREDENTIAL_DEFINITIONS_FILE=examples/issuer-credentials.json \
    "${DATABASE[@]}" PORTITOR_MANAGEMENT_BIND="$management" \
    PORTITOR_MANAGEMENT_API_KEY_FILE="$dir/management.key" PORTITOR_ALLOW_HTTP=true \
    "$BIN/portitor-issuer" >"$WORK/$name.log" 2>&1 &
  PIDS+=($!)
}
start_identity() { # name address management-address trusted-issuers
  local name=$1 address=$2 management=$3 trusted=$4
  local dir=$WORK/$name
  mkdir -p "$dir"
  openssl rand -hex 32 >"$dir/management.key"
  openssl rand -hex 32 >"$dir/sts-client-secret"
  database_for "$name" "$dir/identity.db" || fail "the database of $name"
  openbao_component_key "$WORK/openbao" "$name" >/dev/null || fail "the key of $name in OpenBao"
  oauth2_for "$name"
  env PORTITOR_PARTICIPANT_ID="$(did_web "$address")" PORTITOR_BIND="$address" "${OAUTH2[@]}" \
    PORTITOR_CREDENTIAL_SERVICE_URL="http://$address/cs" "${OPENBAO_SETTINGS[@]}" \
    PORTITOR_OPENBAO_TOKEN_FILE="$WORK/openbao/$name.token" PORTITOR_OPENBAO_KEY="$name" \
    "${DATABASE[@]}" PORTITOR_MANAGEMENT_BIND="$management" \
    PORTITOR_MANAGEMENT_API_KEY_FILE="$dir/management.key" \
    PORTITOR_STS_CLIENT_SECRET_FILE="$dir/sts-client-secret" \
    PORTITOR_TRUSTED_ISSUERS="$trusted" PORTITOR_ALLOW_HTTP=true \
    "$BIN/portitor-identity" >"$WORK/$name.log" 2>&1 &
  PIDS+=($!)
}
register() { # issuer-name issuer-management did
  local issuer=$1 management=$2 did=$3
  curl -sS --fail-with-body -X POST "http://$management/v1/participants" \
    -H "authorization: Bearer $(cat "$WORK/$issuer/management.key")" "${JSON[@]}" \
    -d "$(jq -nc --arg did "$did" --arg m "data space of $issuer" '{did: $did, claims: {memberOf: $m}}')" \
    >/dev/null || fail "register $did at $issuer"
}
request_membership() { # identity-name identity-management issuer-did
  local identity=$1 management=$2 issuer_did=$3
  local key view pid
  key=$(cat "$WORK/$identity/management.key")
  pid=$(curl -sS --fail-with-body -X POST "http://$management/v1/credential-requests" \
    -H "authorization: Bearer $key" "${JSON[@]}" \
    -d "$(jq -nc --arg issuer "$issuer_did" '{issuerDid: $issuer, credentialIds: ["membership-vc20"]}')" |
    jq -r '.holderPid') || fail "$identity asks $issuer_did"
  for _ in $(seq 1 100); do
    view=$(curl -sf "http://$management/v1/credential-requests/$pid" -H "authorization: Bearer $key")
    [[ $(jq -r '.status' <<<"$view") == ISSUED ]] && return 0
    sleep 0.2
  done
  fail "$identity: no credential from $issuer_did: $view"
}
start_connector() { # name address management-address identity-name identity-address trusted-issuers [more VAR=value settings]
  local name=$1 address=$2 management=$3 identity=$4 identity_address=$5 trusted=$6
  shift 6 # the rest: the more VAR=value settings
  mkdir -p "$WORK/$name"
  openssl rand -hex 32 >"$WORK/$name/management.key"
  database_for "$name" "$WORK/$name/connector.db" || fail "the database of $name"
  oauth2_for "$name"
  env PORTITOR_PARTICIPANT_ID="$(did_web "$identity_address")" PORTITOR_BIND="$address" "${OAUTH2[@]}" \
    PORTITOR_PUBLIC_URL="http://$address" "${DATABASE[@]}" \
    PORTITOR_STS_URL="http://$identity_address/sts/token" \
    PORTITOR_STS_CLIENT_SECRET_FILE="$WORK/$identity/sts-client-secret" \
    PORTITOR_TRUSTED_ISSUERS="$trusted" PORTITOR_ALLOW_HTTP=true \
    PORTITOR_STATUS_LIST_CACHE_SECONDS=0 PORTITOR_MANAGEMENT_BIND="$management" \
    PORTITOR_MANAGEMENT_API_KEY_FILE="$WORK/$name/management.key" \
    "$@" "$BIN/portitor-connector" >"$WORK/$name.log" 2>&1 &
  PIDS+=($!)
}
sts_token() { # identity-name identity-address audience-did
  local identity=$1 address=$2 audience=$3
  curl -sf -X POST "http://$address/sts/token" --data-urlencode grant_type=client_credentials \
    --data-urlencode "client_id=$(did_web "$address")" \
    --data-urlencode "client_secret=$(cat "$WORK/$identity/sts-client-secret")" \
    --data-urlencode "audience=$audience" \
    --data-urlencode "bearer_access_scope=org.eclipse.dspace.dcp.vc.type:MembershipCredential" |
    jq -r '.access_token'
}
catalog_status() { # consumer-identity-name consumer-identity-address provider-address provider-did
  local identity=$1 identity_address=$2 provider=$3 provider_did=$4
  local token
  token=$(sts_token "$identity" "$identity_address" "$provider_did") || fail "no STS token from $identity"
  curl -s -o "$WORK/catalog.json" -w '%{http_code}' -X POST "http://$provider/dsp/2025-1/catalog/request" \
    -H "authorization: Bearer $token" "${JSON[@]}" \
    -d '{"@context": ["https://w3id.org/dspace/2025/1/context.jsonld"], "@type": "CatalogRequestMessage"}'
}
api() { # connector-name management-address method path [body]
  local connector=$1 management=$2 method=$3 path=$4
  local args=(-sf -X "$method" "http://$management$path" -H "authorization: Bearer $(cat "$WORK/$connector/management.key")")
  if [[ $# -gt 4 ]]; then
    local body=$5
    args+=("${JSON[@]}" -d "$body")
  fi
  curl "${args[@]}"
}
until_state() { # connector-name management-address path states
  local connector=$1 management=$2 path=$3 states=$4
  local view state
  for _ in $(seq 1 100); do
    view=$(api "$connector" "$management" GET "$path") || fail "read $path"
    state=$(jq -r '.state' <<<"$view")
    if [[ $state =~ ^($states)$ ]]; then echo "$view"; return 0; fi
    sleep 0.2
  done
  fail "$path still $state"
}
# --- calls with an access token (check 3) ---
call() { # token url method [body]: prints the HTTP status; the answer goes to $WORK/answer.json
  local token=$1 url=$2 method=$3
  local args=(-s -o "$WORK/answer.json" -w '%{http_code}' -X "$method" "$url" -H "authorization: Bearer $token")
  if [[ $# -gt 3 ]]; then args+=("${JSON[@]}" -d "$4"); fi
  curl "${args[@]}"
}
expect_status() { # what statuses(regex) status
  local what=$1 expected=$2 status=$3
  [[ $status =~ ^($expected)$ ]] || fail "$what: expected HTTP $expected, got $status: $(head -c 400 "$WORK/answer.json")"
  echo "$what: HTTP $status"
}
until_state_as() { # token url states: prints the record once in one of them
  local token=$1 url=$2 states=$3 status state
  for _ in $(seq 1 100); do
    status=$(call "$token" "$url" GET)
    [[ $status == 200 ]] || fail "read $url: HTTP $status"
    state=$(jq -r '.state' "$WORK/answer.json")
    if [[ $state =~ ^($states)$ ]]; then cat "$WORK/answer.json"; return 0; fi
    sleep 0.2
  done
  fail "$url still $state"
}
audit_lines() { # log: its audit lines, one JSON object each (the fields of the line)
  jq -cR 'fromjson? | select(.target == "portitor::audit") | .fields' "$1"
}
has_line() { # file jq-filter [jq args...]: true when a line of file matches; prints the first
  local file=$1 filter=$2 found
  shift 2
  found=$(jq -c "$@" "select($filter)" "$file" | head -1)
  [[ -n $found ]] && echo "  $found"
}

# a whole exchange: catalog, negotiation, transfer, data pull
exchange() { # label consumer-connector consumer-management consumer-identity consumer-identity-address provider-address provider-did
  local label=$1 connector=$2 management=$3 identity=$4 identity_address=$5 provider=$6 provider_did=$7
  local status offer body pid view agreement endpoint token
  status=$(catalog_status "$identity" "$identity_address" "$provider" "$provider_did")
  [[ $status == 200 ]] || fail "$label: catalog answered $status"
  [[ $(jq -r '.participantId' "$WORK/catalog.json") == "$provider_did" ]] || fail "$label: other participant"
  offer=$(jq -c '.dataset[] | select(.["@id"] == "weather-stations") | .hasPolicy[0]' "$WORK/catalog.json")
  body=$(jq -nc --arg addr "http://$provider/dsp/2025-1" --arg id "$provider_did" --argjson offer "$offer" \
    '{counterPartyAddress: $addr, counterPartyId: $id, datasetId: "weather-stations", offer: $offer}')
  pid=$(api "$connector" "$management" POST /v1/negotiations "$body" | jq -r '.consumerPid') || fail "$label: start"
  view=$(until_state "$connector" "$management" "/v1/negotiations/$pid" 'FINALIZED|TERMINATED')
  [[ $(jq -r '.state' <<<"$view") == FINALIZED ]] || fail "$label: negotiation $(jq -c . <<<"$view")"
  agreement=$(jq -r '.agreement["@id"]' <<<"$view")
  pid=$(api "$connector" "$management" POST /v1/transfers "$(jq -nc --arg a "$agreement" '{agreementId: $a}')" |
    jq -r '.consumerPid') || fail "$label: transfer"
  view=$(until_state "$connector" "$management" "/v1/transfers/$pid" 'STARTED|TERMINATED')
  [[ $(jq -r '.state' <<<"$view") == STARTED ]] || fail "$label: transfer $(jq -c . <<<"$view")"
  endpoint=$(jq -r '.dataAddress.endpoint' <<<"$view")
  token=$(jq -r '.dataAddress.endpointProperties[] | select(.name == "authorization") | .value' <<<"$view")
  curl -sf "$endpoint" -H "authorization: Bearer $token" -o "$WORK/fetched" || fail "$label: fetch"
  cmp -s "$WORK/fetched" examples/data/weather-stations.csv || fail "$label: data differs"
  echo "$label: catalog 200, negotiation FINALIZED, transfer STARTED, data fetched from $endpoint"
}

# The operator console of one organisation: the console's nginx on
# 127.0.0.1:PORT+1 and oauth2-proxy on 127.0.0.1:PORT, in the host's
# network, so nginx reaches the components on 127.0.0.1. The settings are
# those of examples/console/compose.yaml; the browser and oauth2-proxy
# both reach Keycloak here, the browser by the name in `iss`.
start_console() { # name realm port connector-url identity-url issuer-url title (an empty URL: no such component)
  local name=$1 realm=$2 port=$3 connector=$4 identity=$5 issuer=$6 title=$7
  local dir=$WORK/console-$name nginx_port=$(($3 + 1))
  local realm_url=$KEYCLOAK_ISSUER/realms/$realm local_realm_url=$KEYCLOAK_URL/realms/$realm
  mkdir -p "$dir"
  sed "s/^\( *\)listen 8080;/\1listen 127.0.0.1:$nginx_port;/" console/image/nginx.conf >"$dir/nginx.conf"
  grep -q "listen 127.0.0.1:$nginx_port;" "$dir/nginx.conf" || fail "console/image/nginx.conf has no 'listen 8080;' line"
  head -c 32 /dev/urandom >"$dir/cookie-secret"
  cp "$WORK/keycloak/$realm/console.secret" "$dir/client-secret"
  # the images run as their own users and read these files
  chmod a+r "$dir"/*
  CONSOLES+=("portitor-two-data-spaces-console-$name" "portitor-two-data-spaces-console-proxy-$name")
  "${ENGINE[@]}" rm -f "portitor-two-data-spaces-console-$name" "portitor-two-data-spaces-console-proxy-$name" \
    >/dev/null 2>&1 || true
  # the components' addresses are IP addresses: nothing to look up
  "${ENGINE[@]}" run -d --name "portitor-two-data-spaces-console-$name" --network host --read-only --tmpfs /tmp \
    -v "$dir/nginx.conf:/etc/nginx/nginx.conf:ro" -e PORTITOR_CONSOLE_RESOLVER=127.0.0.1 \
    -e "PORTITOR_CONSOLE_CONNECTOR_URL=$connector" -e "PORTITOR_CONSOLE_IDENTITY_URL=$identity" \
    -e "PORTITOR_CONSOLE_ISSUER_URL=$issuer" -e "PORTITOR_CONSOLE_TITLE=$title" "$CONSOLE_IMAGE" >/dev/null || fail "start the console of $name"
  "${ENGINE[@]}" run -d --name "portitor-two-data-spaces-console-proxy-$name" --network host --read-only \
    -v "$dir/client-secret:/run/secrets/console-client-secret:ro" \
    -v "$dir/cookie-secret:/run/secrets/console-cookie-secret:ro" \
    -e OAUTH2_PROXY_HTTP_ADDRESS="127.0.0.1:$port" -e OAUTH2_PROXY_PROVIDER=oidc \
    -e OAUTH2_PROXY_OIDC_ISSUER_URL="$realm_url" -e OAUTH2_PROXY_SKIP_OIDC_DISCOVERY=true \
    -e OAUTH2_PROXY_LOGIN_URL="$realm_url/protocol/openid-connect/auth" \
    -e OAUTH2_PROXY_REDEEM_URL="$local_realm_url/protocol/openid-connect/token" \
    -e OAUTH2_PROXY_OIDC_JWKS_URL="$local_realm_url/protocol/openid-connect/certs" \
    -e OAUTH2_PROXY_CLIENT_ID=portitor-console -e OAUTH2_PROXY_CLIENT_SECRET_FILE=/run/secrets/console-client-secret \
    -e OAUTH2_PROXY_REDIRECT_URL="http://localhost:$port/oauth2/callback" -e OAUTH2_PROXY_CODE_CHALLENGE_METHOD=S256 \
    -e OAUTH2_PROXY_SCOPE="openid profile email" -e OAUTH2_PROXY_EMAIL_DOMAINS='*' \
    -e OAUTH2_PROXY_SKIP_PROVIDER_BUTTON=true -e OAUTH2_PROXY_SESSION_STORE_TYPE=cookie \
    -e OAUTH2_PROXY_COOKIE_SECRET_FILE=/run/secrets/console-cookie-secret \
    -e OAUTH2_PROXY_COOKIE_NAME=__Host-portitor-console -e OAUTH2_PROXY_COOKIE_SECURE=true \
    -e OAUTH2_PROXY_COOKIE_HTTPONLY=true -e OAUTH2_PROXY_COOKIE_SAMESITE=strict \
    -e OAUTH2_PROXY_COOKIE_CSRF_SAMESITE=lax -e OAUTH2_PROXY_COOKIE_REFRESH=4m -e OAUTH2_PROXY_COOKIE_EXPIRE=8h \
    -e OAUTH2_PROXY_PASS_ACCESS_TOKEN=true -e OAUTH2_PROXY_PASS_AUTHORIZATION_HEADER=false \
    -e OAUTH2_PROXY_PASS_BASIC_AUTH=false -e OAUTH2_PROXY_PASS_USER_HEADERS=false \
    -e OAUTH2_PROXY_API_ROUTES='^/api/,^/console/session$' \
    -e OAUTH2_PROXY_UPSTREAMS="http://127.0.0.1:$nginx_port/" \
    "$OAUTH2_PROXY_IMAGE" >/dev/null || fail "start oauth2-proxy for the console of $name"
}
console_wait() { # port
  for _ in $(seq 1 100); do curl -s -o /dev/null "http://127.0.0.1:$1/ping" && return 0; sleep 0.2; done
  fail "the console on port $1 did not answer"
}
# the checks of one console (scripts/console-lib.sh): one sign-in each
console_checks() { # realm port title
  CONSOLE_URL=http://localhost:$2
  CONSOLE_PASSWORDS=$WORK/keycloak/$1
  CONSOLE_JARS=$WORK/console-jars-$1
  mkdir -p "$CONSOLE_JARS"
  console_unsigned_check
  console_sign_in operator
  console_title_check operator "$3"
  console_sign_in reader
}

step "Keycloak in dev mode on $KEYCLOAK_URL (it starts while OpenBao is set up)"
keycloak_prepare "$WORK/keycloak"
keycloak_run "$WORK/keycloak" "$KEYCLOAK_CONTAINER" 19880 || fail "start Keycloak"

step "OpenBao in dev mode on $OPENBAO, for the keys of the issuers and the identities"
openbao_prepare "$WORK/openbao"
"${ENGINE[@]}" rm -f "$OPENBAO_CONTAINER" >/dev/null 2>&1 || true
# the root token is read from its file, so it is on no command line
# shellcheck disable=SC2016 # $(cat ...) is for the container's shell
"${ENGINE[@]}" run -d --name "$OPENBAO_CONTAINER" -p "127.0.0.1:19800:8200" \
  -v "$WORK/openbao/root-token:/run/secrets/openbao-root-token:ro" --entrypoint /bin/sh "$OPENBAO_IMAGE" \
  -c 'BAO_DEV_ROOT_TOKEN_ID=$(cat /run/secrets/openbao-root-token) exec docker-entrypoint.sh server -dev -dev-no-store-token' \
  >/dev/null || fail "start OpenBao"
openbao_wait || fail "OpenBao did not start"
openbao_cli secrets enable transit >/dev/null || fail "enable OpenBao's transit engine"
# what every issuer and identity here sets; each adds its token file and key
OPENBAO_SETTINGS=(PORTITOR_OPENBAO_URL="$OPENBAO")

step "Keycloak: one realm per organisation, with each component's audience"
keycloak_wait || fail "Keycloak did not start"
# each console's client may come back only to that console's callback
keycloak_realm "$WORK/keycloak" consumer-a consumer-a-connector consumer-a-identity consumer-a-issuer \
  http://localhost:19881/oauth2/callback || fail "the realm consumer-a"
keycloak_realm "$WORK/keycloak" organisation organisation-connector organisation-identity organisation-issuer \
  http://localhost:19883/oauth2/callback || fail "the realm organisation"
keycloak_realm "$WORK/keycloak" authority-a authority-a-connector authority-a-identity issuer-a \
  http://localhost:19885/oauth2/callback || fail "the realm authority-a"

step "Two data spaces: issuer A $DID_A, issuer B $DID_B; the data source on $DATA"
start_issuer issuer-a $ISSUER_A 127.0.0.1:19101
start_issuer issuer-b $ISSUER_B 127.0.0.1:19201
( cd examples/data && exec python3 -m http.server --bind 127.0.0.1 19070 ) >"$WORK/data.log" 2>&1 &
PIDS+=($!)
jq --arg data "http://$DATA/" 'map(if .["portitor:source"] then .["portitor:source"] |= sub("^http://[^/]+/"; $data) else . end)' \
  examples/datasets.json >"$WORK/datasets.json"
wait_for "http://$ISSUER_A/.well-known/did.json"; wait_for "http://$ISSUER_B/.well-known/did.json"

step "One consumer in each data space (identity and connector), each trusting only its data space's issuer"
start_identity consumer-a-id 127.0.0.1:19400 127.0.0.1:19401 "$DID_A"
start_identity consumer-b-id 127.0.0.1:19500 127.0.0.1:19501 "$DID_B"
wait_for http://127.0.0.1:19400/.well-known/did.json; wait_for http://127.0.0.1:19500/.well-known/did.json
register issuer-a 127.0.0.1:19101 "$(did_web 127.0.0.1:19400)"
register issuer-b 127.0.0.1:19201 "$(did_web 127.0.0.1:19500)"
request_membership consumer-a-id 127.0.0.1:19401 "$DID_A"
request_membership consumer-b-id 127.0.0.1:19501 "$DID_B"
start_connector consumer-a 127.0.0.1:19410 127.0.0.1:19411 consumer-a-id 127.0.0.1:19400 "$DID_A"
start_connector consumer-b 127.0.0.1:19510 127.0.0.1:19511 consumer-b-id 127.0.0.1:19500 "$DID_B"

if [[ $MODE == shared ]]; then
  step "The organisation: ONE identity that trusts both issuers and holds a membership credential of each"
  start_identity org-id 127.0.0.1:19300 127.0.0.1:19301 "$DID_A,$DID_B"
  wait_for http://127.0.0.1:19300/.well-known/did.json
  ORG_A=127.0.0.1:19300; ORG_B=127.0.0.1:19300; ID_A=org-id; ID_B=org-id
  register issuer-a 127.0.0.1:19101 "$(did_web $ORG_A)"
  register issuer-b 127.0.0.1:19201 "$(did_web $ORG_B)"
  request_membership org-id 127.0.0.1:19301 "$DID_A"
  request_membership org-id 127.0.0.1:19301 "$DID_B"
  curl -sf http://127.0.0.1:19301/v1/credentials -H "authorization: Bearer $(cat "$WORK/org-id/management.key")" |
    jq -c '[.[] | {types: (.types // .credentialType // .type), issuer}]'
else
  step "The organisation: one identity (and DID) per data space"
  start_identity org-id-a 127.0.0.1:19300 127.0.0.1:19301 "$DID_A"
  start_identity org-id-b 127.0.0.1:19350 127.0.0.1:19351 "$DID_B"
  wait_for http://127.0.0.1:19300/.well-known/did.json; wait_for http://127.0.0.1:19350/.well-known/did.json
  ORG_A=127.0.0.1:19300; ORG_B=127.0.0.1:19350; ID_A=org-id-a; ID_B=org-id-b
  register issuer-a 127.0.0.1:19101 "$(did_web $ORG_A)"
  register issuer-b 127.0.0.1:19201 "$(did_web $ORG_B)"
  request_membership org-id-a 127.0.0.1:19301 "$DID_A"
  request_membership org-id-b 127.0.0.1:19351 "$DID_B"
fi

step "The organisation's two connectors: one per data space, each with its own database, datasets file and trusted issuer"
start_connector org-a 127.0.0.1:19310 127.0.0.1:19311 "$ID_A" "$ORG_A" "$DID_A" \
  PORTITOR_DATASETS_FILE="$WORK/datasets.json"
start_connector org-b 127.0.0.1:19320 127.0.0.1:19321 "$ID_B" "$ORG_B" "$DID_B" \
  PORTITOR_DATASETS_FILE="$WORK/datasets.json"
for port in 19410 19510 19310 19320; do wait_for "http://127.0.0.1:$port/health"; done
for port in 19411 19511 19311 19321; do
  curl -sf "http://127.0.0.1:$port/api/check/readiness" >/dev/null || fail "connector on $port is not ready"
done
echo "all four connectors are ready"

step "Inside each data space: the whole exchange works"
exchange "data space A" consumer-a 127.0.0.1:19411 consumer-a-id 127.0.0.1:19400 127.0.0.1:19310 "$(did_web $ORG_A)"
exchange "data space B" consumer-b 127.0.0.1:19511 consumer-b-id 127.0.0.1:19500 127.0.0.1:19320 "$(did_web $ORG_B)"

step "Across data spaces: a member of A is refused by the connector of B, and the other way round"
STATUS=$(catalog_status consumer-a-id 127.0.0.1:19400 127.0.0.1:19320 "$(did_web $ORG_B)")
echo "consumer of A at the organisation's connector for B: HTTP $STATUS"
[[ $STATUS == 401 ]] || fail "expected 401"
STATUS=$(catalog_status consumer-b-id 127.0.0.1:19500 127.0.0.1:19310 "$(did_web $ORG_A)")
echo "consumer of B at the organisation's connector for A: HTTP $STATUS"
[[ $STATUS == 401 ]] || fail "expected 401"

step "Consumer A's people and scripts call its management APIs with their own access tokens (realm consumer-a)"
KC=$WORK/keycloak
OPERATOR=$(keycloak_token "$KC" consumer-a operator) || fail "no access token for operator"
READER=$(keycloak_token "$KC" consumer-a reader) || fail "no access token for reader"
SCRIPTS=$(keycloak_service_token "$KC" consumer-a) || fail "no access token for portitor-scripts"
echo "what Keycloak sends: header $(keycloak_header "$OPERATOR" | jq -c '{alg, typ}')"
echo "  operator: $(keycloak_claims "$OPERATOR" | jq -c '{iss, aud, sub, azp, scope}')"
echo "  reader: $(keycloak_claims "$READER" | jq -c '{sub, scope}')"
CONSUMER_A=http://127.0.0.1:19411
PROVIDER_DID=$(did_web $ORG_A)
STATUS=$(call "$OPERATOR" $CONSUMER_A/v1/catalog/request POST "$(jq -nc --arg addr "http://127.0.0.1:19310/dsp/2025-1" \
  --arg id "$PROVIDER_DID" '{counterPartyAddress: $addr, counterPartyId: $id, protocol: "dataspace-protocol-http:2025-1"}')")
expect_status "operator: POST /v1/catalog/request (management-api:read)" 200 "$STATUS"
OFFER=$(jq -c '.dataset[] | select(.["@id"] == "weather-stations") | .hasPolicy[0]' "$WORK/answer.json")
NEGOTIATION=$(jq -nc --arg addr "http://127.0.0.1:19310/dsp/2025-1" --arg id "$PROVIDER_DID" --argjson offer "$OFFER" \
  '{counterPartyAddress: $addr, counterPartyId: $id, datasetId: "weather-stations", offer: $offer}')
STATUS=$(call "$READER" $CONSUMER_A/v1/negotiations POST "$NEGOTIATION")
expect_status "reader: POST /v1/negotiations" 403 "$STATUS"
jq -e '.detail | contains("management-api:write")' "$WORK/answer.json" >/dev/null ||
  fail "the 403 does not name the scope: $(cat "$WORK/answer.json")"
echo "  detail: $(jq -r '.detail' "$WORK/answer.json")"
STATUS=$(call "$OPERATOR" $CONSUMER_A/v1/negotiations POST "$NEGOTIATION")
expect_status "operator: POST /v1/negotiations (management-api:write)" '20[01]' "$STATUS"
PID=$(jq -r '.consumerPid' "$WORK/answer.json")
VIEW=$(until_state_as "$READER" "$CONSUMER_A/v1/negotiations/$PID" 'FINALIZED|TERMINATED')
[[ $(jq -r '.state' <<<"$VIEW") == FINALIZED ]] || fail "negotiation $(jq -c . <<<"$VIEW")"
echo "reader: GET /v1/negotiations/{consumerPid}: FINALIZED"
STATUS=$(call "$OPERATOR" $CONSUMER_A/v1/transfers POST "$(jq -nc --arg a "$(jq -r '.agreement["@id"]' <<<"$VIEW")" '{agreementId: $a}')")
expect_status "operator: POST /v1/transfers" '20[01]' "$STATUS"
PID=$(jq -r '.consumerPid' "$WORK/answer.json")
VIEW=$(until_state_as "$OPERATOR" "$CONSUMER_A/v1/transfers/$PID" 'STARTED|TERMINATED')
[[ $(jq -r '.state' <<<"$VIEW") == STARTED ]] || fail "transfer $(jq -c . <<<"$VIEW")"
jq -e '.dataAddress.endpoint' <<<"$VIEW" >/dev/null || fail "the operator (management-api:edrs:read) sees no dataAddress"
echo "operator: GET /v1/transfers/{consumerPid}: STARTED, with dataAddress (management-api:edrs:read)"
curl -sf "$(jq -r '.dataAddress.endpoint' <<<"$VIEW")" -o "$WORK/fetched" -H "authorization: Bearer $(jq -r \
  '.dataAddress.endpointProperties[] | select(.name == "authorization") | .value' <<<"$VIEW")" || fail "fetch"
cmp -s "$WORK/fetched" examples/data/weather-stations.csv || fail "data differs"
echo "  the data fetched with it"
STATUS=$(call "$READER" "$CONSUMER_A/v1/transfers/$PID" GET)
expect_status "reader: GET /v1/transfers/{consumerPid}" 200 "$STATUS"
jq -e 'has("dataAddress") | not' "$WORK/answer.json" >/dev/null || fail "the reader sees the dataAddress"
echo "  without dataAddress (no management-api:edrs:read)"
STATUS=$(call "$(cat "$WORK/consumer-a/management.key")" "$CONSUMER_A/v1/transfers/$PID" GET)
expect_status "API key: GET /v1/transfers/{consumerPid}" 200 "$STATUS"
jq -e '.dataAddress.endpoint' "$WORK/answer.json" >/dev/null || fail "the API key sees no dataAddress"
echo "  with dataAddress: the key keeps every right"
STATUS=$(call "$SCRIPTS" "$CONSUMER_A/v1/transfers/$PID/completion" POST)
expect_status "portitor-scripts (client credentials): POST /v1/transfers/{consumerPid}/completion" '20[0-4]' "$STATUS"
STATUS=$(call "$READER" http://127.0.0.1:19401/v1/credentials GET)
expect_status "reader: identity GET /v1/credentials (identity-api:read)" 200 "$STATUS"
STATUS=$(call "$READER" http://127.0.0.1:19401/v1/credential-requests POST \
  "$(jq -nc --arg issuer "$DID_A" '{issuerDid: $issuer, credentialIds: ["membership-vc20"]}')")
expect_status "reader: identity POST /v1/credential-requests" 403 "$STATUS"
STATUS=$(call "$OPERATOR" http://127.0.0.1:19311/v1/provided-transfers GET)
expect_status "consumer A's operator at the organisation's connector (another issuer)" 401 "$STATUS"

step "The audit lines of consumer A's connector name the token's iss and sub"
audit_lines "$WORK/consumer-a.log" >"$WORK/audit.jsonl"
OPERATOR_SUB=$(keycloak_claims "$OPERATOR" | jq -r '.sub')
READER_SUB=$(keycloak_claims "$READER" | jq -r '.sub')
# shellcheck disable=SC2016 # $sub and $iss are jq's variables
has_line "$WORK/audit.jsonl" '.method == "POST" and .route == "/v1/negotiations" and .actor == "token"
  and .issuer == $iss and .subject == $sub and .result < 300' --arg sub "$OPERATOR_SUB" \
  --arg iss "$(keycloak_issuer consumer-a)" || fail "no audit line for the operator's negotiation"
# shellcheck disable=SC2016 # $sub is jq's variable
has_line "$WORK/audit.jsonl" '.result == 403 and .subject == $sub' --arg sub "$READER_SUB" ||
  fail "no audit line for the reader's refused call"
# shellcheck disable=SC2016 # $sub is jq's variable
has_line "$WORK/audit.jsonl" '.dataAddress == true and .subject == $sub' --arg sub "$OPERATOR_SUB" ||
  fail "no audit line for the operator's read of the dataAddress"

step "The organisation's people (realm organisation) and issuer A's (realm authority-a)"
ORG_OPERATOR=$(keycloak_token "$KC" organisation operator) || fail "no access token for the organisation's operator"
for port in 19311 19321; do
  STATUS=$(call "$ORG_OPERATOR" "http://127.0.0.1:$port/v1/provided-transfers" GET)
  expect_status "organisation's operator: GET /v1/provided-transfers on 127.0.0.1:$port" 200 "$STATUS"
done
AUTHORITY_READER=$(keycloak_token "$KC" authority-a reader) || fail "no access token for issuer A's reader"
STATUS=$(call "$AUTHORITY_READER" http://127.0.0.1:19101/v1/participants GET)
expect_status "issuer A's reader: GET /v1/participants (issuer-admin-api:read)" 200 "$STATUS"
STATUS=$(call "$AUTHORITY_READER" http://127.0.0.1:19101/v1/participants POST \
  "$(jq -nc '{did: "did:web:example.org", claims: {memberOf: "nobody"}}')")
expect_status "issuer A's reader: POST /v1/participants" 403 "$STATUS"

step "The operator consoles of consumer A, the organisation (data space A) and authority A"
start_console consumer-a consumer-a 19881 http://127.0.0.1:19411 http://127.0.0.1:19401 "" "Consumer A"
start_console organisation organisation 19883 http://127.0.0.1:19311 http://127.0.0.1:19301 "" "The organisation"
start_console authority-a authority-a 19885 "" "" http://127.0.0.1:19101 "Authority A"
for port in 19881 19883 19885; do console_wait "$port"; done
console_checks consumer-a 19881 "Consumer A"
answer=$(console_call operator GET /api/connector/v1/transfers)
console_expect "consumer A's operator: the transfers page" "$answer" 200
TRANSFER=$(console_body "$answer" | jq -er '.transfers[0].consumerPid') || fail "no transfer of consumer A in the list"
answer=$(console_call reader GET "/api/connector/v1/transfers/$TRANSFER")
console_expect "consumer A's reader: transfer $TRANSFER" "$answer" 200
console_body "$answer" | jq -e 'has("dataAddress") | not' >/dev/null || fail "the reader sees the data address"
echo "  without dataAddress"
console_checks organisation 19883 "The organisation"
answer=$(console_call operator GET /api/connector/v1/provided-transfers)
console_expect "the organisation's operator: the transfers it provides" "$answer" 200
echo "  $(console_body "$answer" | jq '.transfers | length') provided transfers on the first page"
answer=$(console_call operator GET /api/identity/v1/credentials)
console_expect "the organisation's operator: its identity's credentials" "$answer" 200
console_checks authority-a 19885 "Authority A"
answer=$(console_call reader GET /api/issuer/v1/participants)
console_expect "authority A's reader: the participants" "$answer" 200
answer=$(console_call reader POST /api/issuer/v1/participants \
  "$(jq -nc '{did: "did:web:example.org", claims: {memberOf: "nobody"}}')")
console_expect "authority A's reader tries to register a participant" "$answer" 403
answer=$(console_call operator GET /api/connector/v1/transfers)
console_expect "authority A's console has no connector" "$answer" 404

if [[ $MODE == shared ]]; then
  step "The disclosure of a shared DID: what a verifier of data space A gets when it asks for MembershipCredential"
  # as a verifier does: a token of consumer A for the organisation, carrying the
  # organisation's access token, then the presentation query
  ORG_TOKEN=$(sts_token org-id 127.0.0.1:19300 "$(did_web 127.0.0.1:19400)")
  ACCESS=$(cut -d. -f2 <<<"$ORG_TOKEN" | tr '_-' '/+' | base64 -d 2>/dev/null | jq -r '.token' || true)
  VERIFIER_TOKEN=$(curl -sf -X POST http://127.0.0.1:19400/sts/token --data-urlencode grant_type=client_credentials \
    --data-urlencode "client_id=$(did_web 127.0.0.1:19400)" \
    --data-urlencode "client_secret=$(cat "$WORK/consumer-a-id/sts-client-secret")" \
    --data-urlencode "audience=$(did_web 127.0.0.1:19300)" --data-urlencode "token=$ACCESS" | jq -r '.access_token') ||
    fail "the STS of consumer A gave no token for the organisation's credential service"
  curl -s -X POST http://127.0.0.1:19300/cs/presentations/query -H "authorization: Bearer $VERIFIER_TOKEN" \
    "${JSON[@]}" -d '{"@context": ["https://w3id.org/dspace-dcp/v1.0/dcp.jsonld"],
      "type": "PresentationQueryMessage", "scope": ["org.eclipse.dspace.dcp.vc.type:MembershipCredential"]}' \
    >"$WORK/presentation.json"
  python3 - "$WORK/presentation.json" <<'PY'
import base64, json, sys
def claims(jwt):
    part = jwt.split(".")[1]
    return json.loads(base64.urlsafe_b64decode(part + "=" * (-len(part) % 4)))
answer = json.load(open(sys.argv[1]))
presentations = answer.get("presentation")
if not presentations:
    sys.exit("no presentation in the answer: " + json.dumps(answer)[:300])
issuers = set()
for jwt in presentations:
    vp = claims(jwt)
    held = (vp.get("vp") or vp).get("verifiableCredential", [])
    for credential in held:
        if isinstance(credential, dict):
            credential = credential.get("id", "").split(",")[-1]
        vc = claims(credential)
        body = vc.get("vc") or vc
        issuers.add(body.get("issuer") or vc.get("iss"))
        print("presented:", body.get("type"), "issued by", body.get("issuer") or vc.get("iss"))
if len(issuers) != 2:
    sys.exit("expected the membership credentials of both issuers")
PY
  echo "the verifier of A sees that the organisation is also a member of B; its own check skips B's credential (the exchange above worked)"
fi
step "Done ($MODE)"

# KEEP=1: everything stays up until Enter, to try the consoles in a browser
if [[ ${KEEP:-} == 1 && -t 0 ]]; then
  echo "The consoles: consumer A http://localhost:19881, the organisation http://localhost:19883,"
  echo "authority A http://localhost:19885. Sign in as operator or reader; the passwords are in"
  echo "$WORK/keycloak/<realm>/ (realms consumer-a, organisation, authority-a)."
  read -r -p "Press Enter to stop everything. " _
fi
