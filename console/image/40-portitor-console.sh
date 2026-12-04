#!/bin/sh
# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
#
# Writes the forwarding rules of the portitor-console image (ADR 0035)
# into /tmp/portitor-console/, from its settings. nginx's entrypoint runs
# it before nginx starts; a wrong setting stops the start.
#
#   PORTITOR_CONSOLE_CONNECTOR_URL  the connector's management API, for example http://connector:8081
#   PORTITOR_CONSOLE_IDENTITY_URL   the identity's management API, for example http://identity:8091
#   PORTITOR_CONSOLE_ISSUER_URL     the issuer's management API, for example http://issuer:8071
#   PORTITOR_CONSOLE_CA_FILE        CA certificates (PEM) to check an https:// address;
#                                   default: the image's bundle
#   PORTITOR_CONSOLE_RESOLVER       DNS servers that resolve the host names of the
#                                   addresses, separated by spaces; default: the
#                                   nameserver lines of /etc/resolv.conf
#   PORTITOR_CONSOLE_TITLE          whose console this is, shown in each page's
#                                   header and title, for example "HDAB"
#                                   (as appTitle in Eclipse EDC's DataDashboard);
#                                   default: Portitor console
#
# Each address is a scheme, a host name or IPv4 address, and a port: no
# path. A component without an address has no /api/ rule, and its page
# says it is not set up. Spaces around a value are dropped, and an empty
# value means "not set" (as for every Portitor setting).
#
# The rules are an allow-list (RFC 10017, section 6.1.3.6): each prefix
# /api/<component>/v1/ goes to /v1/ of that one address, with the methods
# the management APIs use. The path goes on as the browser sent it, not
# decoded or normalised by nginx: an id may hold an encoded "/" (a
# credential id that is a URL) or "%3A" (a did:web DID with a port). A
# path with a "." or ".." segment, plain or encoded, is refused with 400.
# The person's access token, which oauth2-proxy sends in
# X-Forwarded-Access-Token, goes into Authorization: Bearer; the cookie
# and the other headers oauth2-proxy adds are not forwarded.
#
# nginx looks the host names up when a call needs them (a variable in
# proxy_pass, and a resolver), so a component that gets a new address
# (a container started again) is still found.
set -eu

out=/tmp/portitor-console
mkdir -p "$out"
rm -f "$out"/*.conf

# trimmed value of the variable named $1. The eval reads the variable
# whose name is in $1 (a name written in this file, never a value):
# with $1 = PORTITOR_CONSOLE_CA_FILE it runs
# value=${PORTITOR_CONSOLE_CA_FILE:-}
setting() {
  eval "value=\${$1:-}"
  # shellcheck disable=SC2154 # set by eval
  printf '%s' "$value" | sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//'
}

ca_file=$(setting PORTITOR_CONSOLE_CA_FILE)
if [ -z "$ca_file" ]; then
  ca_file=/etc/ssl/certs/ca-certificates.crt
fi
case "$ca_file" in
  *[!A-Za-z0-9_./-]*)
    echo "$0: PORTITOR_CONSOLE_CA_FILE may hold only letters, digits and _ . / -" >&2
    exit 1
    ;;
esac

# a newline, to refuse it in a value (the shell drops a trailing newline
# of $(...), hence the "x" that is cut off again)
newline=$(printf '\nx')
newline=${newline%x}

# the DNS servers: the setting, or the nameservers of /etc/resolv.conf
# (Docker's and Podman's networks write theirs there), IPv6 ones in []
resolver=$(setting PORTITOR_CONSOLE_RESOLVER)
if [ -z "$resolver" ]; then
  resolver=$(awk 'BEGIN { ORS = " " } $1 == "nameserver" { if ($2 ~ ":") { print "[" $2 "]" } else { print $2 } }' /etc/resolv.conf)
  resolver=${resolver% }
fi
if [ -z "$resolver" ]; then
  echo "$0: no DNS server: set PORTITOR_CONSOLE_RESOLVER" >&2
  exit 1
fi
# only addresses (letters, digits, . : [ ]) and spaces, on one line, so
# the value cannot change the nginx configuration: tr deletes the
# allowed characters, anything left is refused
case "$resolver" in
  *"$newline"*) not_allowed=newline ;;
  *) not_allowed=$(printf '%s' "$resolver" | tr -d '0-9A-Za-z.:[] -') ;;
esac
if [ -n "$not_allowed" ]; then
  echo "$0: PORTITOR_CONSOLE_RESOLVER may hold only addresses separated by spaces, not \"$resolver\"" >&2
  exit 1
fi
cat > "$out/resolver.conf" <<EOF
# written by $0
resolver $resolver valid=10s;
resolver_timeout 5s;
EOF
echo "$0: host names are looked up at $resolver"

# the title: at most 80 letters, digits, spaces and . , ( ) & _ -, so
# the value cannot change the nginx configuration or the JSON it is
# written into (tr deletes the allowed characters, anything left is
# refused)
title=$(setting PORTITOR_CONSOLE_TITLE)
if [ -z "$title" ]; then
  title="Portitor console"
fi
case "$title" in
  *"$newline"*) not_allowed=newline ;;
  *) not_allowed=$(printf '%s' "$title" | tr -d '0-9A-Za-z .,()&_-') ;;
esac
if [ -n "$not_allowed" ] || [ "${#title}" -gt 80 ]; then
  echo "$0: PORTITOR_CONSOLE_TITLE may hold at most 80 letters, digits, spaces and . , ( ) & _ -, not \"$title\"" >&2
  exit 1
fi
echo "$0: the console's title is \"$title\""

components_json=""

# rule component variable: writes the rule of one component, if set
rule() {
  component=$1
  address=$(setting "$2")
  if [ -z "$address" ]; then
    echo "$0: $2 is not set: no $component in this console"
    components_json="$components_json\"$component\":false,"
    return 0
  fi
  # only scheme://host:port (or scheme://host), so the value cannot
  # change the nginx configuration it is written into. grep checks each
  # line on its own, so a value of several lines is refused first
  case "$address" in
    *"$newline"*)
      echo "$0: $2 must be one line" >&2
      exit 1
      ;;
  esac
  if ! printf '%s' "$address" | grep -Eq '^https?://[A-Za-z0-9.-]+(:[0-9]{1,5})?/?$'; then
    echo "$0: $2 must be http(s)://host:port with no path, not \"$address\"" >&2
    exit 1
  fi
  address=${address%/}
  tls=""
  case "$address" in
    https://*)
      tls="
    proxy_ssl_verify on;
    proxy_ssl_server_name on;
    proxy_ssl_trusted_certificate $ca_file;"
      ;;
  esac
  # In this here-document, $0, $2, $component, $address and $tls are
  # the shell's values; \$name is written as $name, an nginx variable
  cat > "$out/api-$component.conf" <<EOF
# written by $0 from $2
location ~ ^/api/$component/v1/ {
    # CSRF defence (RFC 10017, section 6.1.3.3): the page sends this
    # header on every call, a form or a link of another site cannot
    if (\$http_x_portitor_console != "1") {
        return 403;
    }
    # only through oauth2-proxy, which adds the person's token
    if (\$http_x_forwarded_access_token = "") {
        return 401;
    }
    limit_except GET POST PUT DELETE {
        deny all;
    }
    # the path as the browser sent it (\$request_uri), without
    # /api/$component; \$uri is decoded and normalised
    set \$portitor_path "";
    if (\$request_uri ~ "^/api/$component(?<portitor_rest>/v1/[^?]*)(?<portitor_query>\\?.*)?\$") {
        set \$portitor_path "\$portitor_rest\$portitor_query";
    }
    if (\$portitor_path = "") {
        return 400;
    }
    # no "." or ".." segment, plain or encoded (%2e, %2f)
    if (\$portitor_rest ~* "(/|%2f)(\\.|%2e){1,2}(/|%2f|\$)") {
        return 400;
    }
    # a variable: nginx looks the host up at each call (resolver.conf)
    set \$portitor_upstream "$address";
    proxy_pass \$portitor_upstream\$portitor_path;
    proxy_http_version 1.1;
    proxy_set_header Connection "";
    proxy_set_header Host \$proxy_host;
    proxy_set_header Authorization "Bearer \$http_x_forwarded_access_token";
    proxy_set_header X-Forwarded-Access-Token "";
    proxy_set_header Cookie "";
    proxy_set_header X-Portitor-Console "";
    proxy_set_header X-Forwarded-User "";
    proxy_set_header X-Forwarded-Email "";
    proxy_set_header X-Forwarded-Groups "";
    proxy_set_header X-Forwarded-Preferred-Username "";
    proxy_redirect off;$tls
}
EOF
  echo "$0: /api/$component/v1/ goes to $address/v1/"
  components_json="$components_json\"$component\":true,"
}

rule connector PORTITOR_CONSOLE_CONNECTOR_URL
rule identity PORTITOR_CONSOLE_IDENTITY_URL
rule issuer PORTITOR_CONSOLE_ISSUER_URL

# the "check session" endpoint (RFC 10017, section 6.1.2.1): the claims of
# the token (not the token), the console's title and which components
# are set up.
# ${components_json%,} is the list without its last comma
cat > "$out/session.conf" <<EOF
# written by $0
location = /console/session {
    if (\$http_x_portitor_console != "1") {
        return 403;
    }
    if (\$http_x_forwarded_access_token = "") {
        return 401;
    }
    default_type application/json;
    return 200 '{"claims":"\$access_token_claims","title":"$title","components":{${components_json%,}}}';
}
EOF
