# shellcheck shell=bash
# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
#
# The Keycloak server of a manual scenario (ADR 0034): an organisation's
# identity provider, which gives the people and the scripts of a
# participant access tokens for the management APIs. Sourced, not run,
# by the scenarios' run.sh. The realm is examples/keycloak/realm.json;
# docs/DEPLOYING.md, "Users and roles", explains it.
#
# A demo setup, not production: Keycloak runs with `start-dev` (in
# memory, plain HTTP), the admin password is made for the run, and two
# demo users sign in with the password grant. What is the same as in
# production: one realm per organisation, a client scope per Portitor
# scope with an audience mapper, `at+jwt` access tokens signed with
# RS256, and roles that decide which scopes a person gets.
#
# The caller sets:
#   KEYCLOAK_URL     where this machine reaches Keycloak, for example
#                    http://127.0.0.1:18080
#   KEYCLOAK_ISSUER  (optional) the base of `iss`, when Keycloak has a
#                    fixed hostname (KC_HOSTNAME); KEYCLOAK_URL by default.
#                    Keycloak forms `iss` as <base>/realms/<realm>.
#
#   keycloak_prepare DIR         writes DIR/admin-password (before the
#                                container starts, which reads it from
#                                /run/secrets/keycloak-admin-password)
#   keycloak_run DIR NAME PORT   starts Keycloak in a container NAME on
#                                127.0.0.1:PORT (ENGINE from
#                                scripts/container-engine.sh); for
#                                Compose, see keycloak_compose_command
#   keycloak_wait                until Keycloak answers
#   keycloak_realm DIR REALM CONNECTOR-AUDIENCE IDENTITY-AUDIENCE ISSUER-AUDIENCE [CONSOLE-REDIRECT-URI]
#                                the realm from examples/keycloak/realm.json,
#                                with each component's audience, the users
#                                "operator" and "reader" and the two client
#                                secrets made for the run: written to
#                                DIR/REALM/{operator,reader}.password and
#                                DIR/REALM/{scripts,console}.secret
#   keycloak_issuer REALM        the `iss` of its tokens (PORTITOR_OAUTH2_ISSUER)
#   keycloak_jwks_url REALM [BASE]
#                                its JWK Set (PORTITOR_OAUTH2_JWKS_URL); BASE
#                                is where the component reaches Keycloak,
#                                KEYCLOAK_URL by default
#   keycloak_token DIR REALM USER
#                                an access token of that user (password
#                                grant, client portitor-cli)
#   keycloak_service_token DIR REALM
#                                an access token of the client
#                                portitor-scripts (client credentials grant)
#   keycloak_claims TOKEN        the token's claims, JSON
#   keycloak_header TOKEN        the token's JOSE header, JSON

# Keycloak 26.8.2, the multi-architecture index (quay.io, checked 2026-12-03)
KEYCLOAK_IMAGE=quay.io/keycloak/keycloak:26.8.2@sha256:7e66a96e4739239070aeaf72e4c5decf0f7f682cfc725b9f7ea2b336eaba38b3
KEYCLOAK_REALM_TEMPLATE=examples/keycloak/realm.json

# The container's command: the admin password is read from its file, so it
# is on no command line. For Compose: entrypoint ["/bin/sh", "-c"] and this
# as the command, with the file mounted at the same place. The heap is
# capped: in a container without a memory limit, kc.sh's default takes
# half of the machine's memory at start (InitialRAMPercentage=50).
# shellcheck disable=SC2016 # $(cat ...) is for the container's shell
KEYCLOAK_COMMAND='JAVA_OPTS_KC_HEAP="-Xms64m -Xmx512m" KC_BOOTSTRAP_ADMIN_USERNAME=admin KC_BOOTSTRAP_ADMIN_PASSWORD=$(cat /run/secrets/keycloak-admin-password) exec /opt/keycloak/bin/kc.sh start-dev'

keycloak_prepare() { # dir
  local dir=$1
  mkdir -p "$dir"
  # the subshell keeps umask 077 to this file: no one else may read it
  # while it is written
  (umask 077 && openssl rand -hex 16 | tr -d '\n' >"$dir/admin-password") # no newline: curl sends a file as it is
  # Keycloak runs as user 1000 in its image and must read it
  chmod a+r "$dir/admin-password"
}

keycloak_run() { # dir name port
  local dir=$1 name=$2 port=$3
  "${ENGINE[@]}" rm -f "$name" >/dev/null 2>&1 || true
  # KC_HOSTNAME, when set, fixes `iss` whatever address a caller uses
  "${ENGINE[@]}" run -d --name "$name" -p "127.0.0.1:$port:8080" \
    -e "KC_HOSTNAME=${KEYCLOAK_ISSUER:-}" \
    -v "$dir/admin-password:/run/secrets/keycloak-admin-password:ro" \
    --entrypoint /bin/sh "$KEYCLOAK_IMAGE" -c "$KEYCLOAK_COMMAND" >/dev/null
}

keycloak_wait() {
  # start-dev takes 10 to 40 seconds
  for _ in $(seq 1 300); do
    curl -sf "$KEYCLOAK_URL/realms/master" >/dev/null && return 0
    sleep 0.5
  done
  echo "Keycloak did not answer on $KEYCLOAK_URL" >&2
  return 1
}

keycloak_admin_header() { # dir: writes DIR/admin.header, "authorization: Bearer <the admin's access token>"
  local dir=$1 token
  token=$(curl -sS --fail-with-body "$KEYCLOAK_URL/realms/master/protocol/openid-connect/token" \
    --data-urlencode grant_type=password --data-urlencode client_id=admin-cli \
    --data-urlencode username=admin --data-urlencode "password@$dir/admin-password" |
    jq -er '.access_token') || return 1
  # a file for curl's -H @file, so the token is on no command line;
  # printf is a shell builtin, it starts no process
  (umask 077 && printf 'authorization: Bearer %s\n' "$token" >"$dir/admin.header")
}

keycloak_realm() { # dir realm connector-audience identity-audience issuer-audience [console-redirect-uri]
  local dir=$1 realm=$2 connector=$3 identity=$4 issuer=$5 redirect=${6:-http://127.0.0.1/oauth2/callback}
  local secrets=$dir/$realm secret
  mkdir -p "$secrets"
  for secret in operator.password reader.password scripts.secret console.secret; do
    (umask 077 && openssl rand -hex 16 | tr -d '\n' >"$secrets/$secret")
  done
  keycloak_admin_header "$dir" || return 1
  # the template's @NAME@ placeholders, then the users' passwords; the
  # secrets are read from their files and the realm goes on stdin, the
  # admin's token from a header file: no secret is on a command line
  jq --arg realm "$realm" --arg connector "$connector" --arg identity "$identity" --arg issuer "$issuer" \
    --arg redirect "$redirect" --rawfile scripts "$secrets/scripts.secret" \
    --rawfile console "$secrets/console.secret" --rawfile operator "$secrets/operator.password" \
    --rawfile reader "$secrets/reader.password" '
    def fill: gsub("@REALM@"; $realm) | gsub("@CONNECTOR_AUDIENCE@"; $connector)
      | gsub("@IDENTITY_AUDIENCE@"; $identity) | gsub("@ISSUER_AUDIENCE@"; $issuer)
      | gsub("@CONSOLE_REDIRECT_URI@"; $redirect)
      | gsub("@SCRIPTS_SECRET@"; $scripts | rtrimstr("\n")) | gsub("@CONSOLE_SECRET@"; $console | rtrimstr("\n"));
    def password($value): [{type: "password", value: ($value | rtrimstr("\n")), temporary: false}];
    walk(if type == "string" then fill else . end)
    | .users |= map(if .username == "operator" then .credentials = password($operator)
                    elif .username == "reader" then .credentials = password($reader) else . end)' \
    "$KEYCLOAK_REALM_TEMPLATE" |
    curl -sS --fail-with-body -X POST "$KEYCLOAK_URL/admin/realms" -H "@$dir/admin.header" \
      -H 'content-type: application/json' --data-binary @- || return 1
  rm -f "$dir/admin.header"
  echo "Keycloak: realm $realm (audiences $connector, $identity, $issuer; users operator and reader)"
}

keycloak_issuer() { # realm
  echo "${KEYCLOAK_ISSUER:-$KEYCLOAK_URL}/realms/$1"
}

keycloak_jwks_url() { # realm [base]
  echo "${2:-$KEYCLOAK_URL}/realms/$1/protocol/openid-connect/certs"
}

keycloak_token() { # dir realm user
  local dir=$1 realm=$2 user=$3
  curl -sS --fail-with-body "$KEYCLOAK_URL/realms/$realm/protocol/openid-connect/token" \
    --data-urlencode grant_type=password --data-urlencode client_id=portitor-cli \
    --data-urlencode "username=$user" --data-urlencode "password@$dir/$realm/$user.password" |
    jq -er '.access_token'
}

keycloak_service_token() { # dir realm
  local dir=$1 realm=$2
  curl -sS --fail-with-body "$KEYCLOAK_URL/realms/$realm/protocol/openid-connect/token" \
    --data-urlencode grant_type=client_credentials --data-urlencode client_id=portitor-scripts \
    --data-urlencode "client_secret@$dir/$realm/scripts.secret" |
    jq -er '.access_token'
}

keycloak_jwt_part() { # token index: one base64url part of a JWT, decoded
  local part
  part=$(cut -d. -f"$2" <<<"$1" | tr '_-' '/+')
  while (($(printf '%s' "$part" | wc -c) % 4)); do part+='='; done
  printf '%s' "$part" | base64 -d
}

keycloak_claims() { # token: the claims of a JWT, decoded
  local token=$1
  keycloak_jwt_part "$token" 2
}

keycloak_header() { # token: the header of a JWT, decoded
  local token=$1
  keycloak_jwt_part "$token" 1
}
