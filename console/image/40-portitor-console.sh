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
#
# Each address is a scheme, a host name or IPv4 address, and a port: no
# path. A component without an address has no /api/ rule, and its page
# says it is not set up. Spaces around a value are dropped, and an empty
# value means "not set" (as for every Portitor setting).
#
# The rules are an allow-list (RFC 10017, section 6.1.3.6): each prefix
# /api/<component>/v1/ goes to /v1/ of that one address, with the methods
# the management APIs use. The person's access token, which oauth2-proxy
# sends in X-Forwarded-Access-Token, goes into Authorization: Bearer; the
# cookie and the other headers oauth2-proxy adds are not forwarded.
set -eu

out=/tmp/portitor-console
mkdir -p "$out"
rm -f "$out"/*.conf

# trimmed value of the variable named $1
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
  # change the nginx configuration it is written into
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
  cat > "$out/api-$component.conf" <<EOF
# written by $0 from $2
location /api/$component/v1/ {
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
    proxy_pass $address/v1/;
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
# the token (not the token) and which components are set up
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
    return 200 '{"claims":"\$access_token_claims","components":{${components_json%,}}}';
}
EOF
