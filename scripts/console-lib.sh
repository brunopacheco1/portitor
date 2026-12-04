# shellcheck shell=bash
# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
#
# The checks of an operator console in a manual scenario (ADR 0035). They
# go the way a browser goes, with curl and a cookie jar per person: sign in
# at Keycloak through oauth2-proxy, then make the calls the console's pages
# make (console/js/) with the header X-Portitor-Console. Sourced, not run.
# The caller defines fail (scripts/scenario-lib.sh has one).
#
# The caller sets:
#   CONSOLE_URL        where the browser opens the console, for example
#                      http://localhost:18141
#   CONSOLE_PASSWORDS  the folder of the people's passwords,
#                      <keycloak_realm's DIR>/<realm>
#   CONSOLE_JARS       a folder for the cookie jars, one file per person
#
#   console_sign_in USER          signs USER in; the session is in CONSOLE_JARS/USER
#   console_call USER METHOD PATH [BODY]
#                                 a call with USER's session; prints the
#                                 body, then the HTTP status on the last line
#   console_status ANSWER         the status of an answer of console_call
#   console_body ANSWER           its body
#   console_expect WHAT ANSWER STATUS
#                                 stops with fail unless the status is STATUS
#   console_scope USER            the scopes of USER's access token, as the
#                                 page reads them from /console/session
#   console_title_check USER TITLE
#                                 stops with fail unless the console's
#                                 title (PORTITOR_CONSOLE_TITLE), as the
#                                 page reads it from /console/session, is TITLE
#   console_unsigned_check        without a session: the page sends the
#                                 browser to sign in, a call gets 401

console_sign_in() { # user
  local user=$1 jar=$CONSOLE_JARS/$1 page action
  # oauth2-proxy sends the browser to Keycloak (code flow with PKCE), whose
  # answer is its login form
  page=$(curl -sS -L -c "$jar" -b "$jar" "$CONSOLE_URL/oauth2/start?rd=/") || fail "$user: start the sign-in"
  action=$(grep -o 'id="kc-form-login"[^>]*action="[^"]*"' <<<"$page" | sed 's/.*action="\([^"]*\)".*/\1/; s/&amp;/\&/g')
  [[ -n $action ]] || action=$(grep -o 'action="[^"]*login-actions/authenticate[^"]*"' <<<"$page" | head -1 | sed 's/action="\([^"]*\)"/\1/; s/&amp;/\&/g')
  [[ -n $action ]] || fail "$user: no login form at Keycloak"
  # the form, then Keycloak's redirect to /oauth2/callback, then oauth2-proxy's
  # redirect to the console with the session cookie
  curl -sS -L -o /dev/null -c "$jar" -b "$jar" --data-urlencode "username=$user" \
    --data-urlencode "password@$CONSOLE_PASSWORDS/$user.password" --data-urlencode credentialId= \
    "$action" || fail "$user: sign in"
  grep -q '__Host-portitor-console' "$jar" || fail "$user: no session cookie from oauth2-proxy"
  echo "$user signed in through oauth2-proxy at $CONSOLE_URL"
}

console_call() { # user method path [body]
  local user=$1 method=$2 path=$3 body=${4:-}
  local args=(-sS -b "$CONSOLE_JARS/$user" -X "$method" -H 'X-Portitor-Console: 1' -H 'Accept: application/json'
    -w '\n%{http_code}')
  if [[ -n $body ]]; then args+=(-H 'Content-Type: application/json' --data-binary "$body"); fi
  curl "${args[@]}" "$CONSOLE_URL$path"
}

console_status() { # answer
  local answer=$1
  tail -n 1 <<<"$answer"
}

console_body() { # answer
  local answer=$1
  sed '$d' <<<"$answer"
}

console_expect() { # what answer status
  local what=$1 answer=$2 expected=$3
  [[ $(console_status "$answer") == "$expected" ]] ||
    fail "$what: HTTP $(console_status "$answer"), expected $expected: $(console_body "$answer")"
  echo "$what: HTTP $expected"
}

console_scope() { # user
  local user=$1 session claims
  session=$(console_call "$user" GET /console/session)
  console_expect "$user's session" "$session" 200 >/dev/null
  # the claims part of the token, base64url without padding
  claims=$(console_body "$session" | jq -r .claims | tr '_-' '/+')
  while (($(printf '%s' "$claims" | wc -c) % 4)); do claims+='='; done
  printf '%s' "$claims" | base64 -d | jq -r .scope
}

console_title_check() { # user title
  local user=$1 expected=$2 session title
  session=$(console_call "$user" GET /console/session)
  console_expect "$user's session" "$session" 200 >/dev/null
  title=$(console_body "$session" | jq -r .title)
  [[ $title == "$expected" ]] || fail "the console's title is \"$title\", expected \"$expected\""
  echo "the console says whose it is: \"$title\""
}

console_unsigned_check() {
  local location answer
  location=$(curl -sS -o /dev/null -D - "$CONSOLE_URL/" | tr -d '\r' | grep -i '^location:' || true)
  [[ $location == *"/oauth2/"* || $location == *"/realms/"* ]] ||
    fail "the console did not send an unknown browser to sign in: $location"
  answer=$(curl -sS -w '\n%{http_code}' -H 'X-Portitor-Console: 1' "$CONSOLE_URL/api/connector/v1/transfers")
  console_expect "a call without a session" "$answer" 401
}
