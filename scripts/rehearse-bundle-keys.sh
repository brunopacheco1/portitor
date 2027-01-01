#!/usr/bin/env bash
# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
#
# A rehearsal of ADR 0043 with the real programs: a dataspace authority
# (portitor-issuer and its `bundle` commands) and two members
# (portitor-connector and portitor-identity), on this machine. The authority's steps are the ones
# of docs/OPERATING.md ("Changing the bundle key") and docs/DEPLOYING.md
# ("Signed pointer to the newest version"); when a step changes there,
# change it here too.
#
#  1. A first bundle. One member follows the newest version, looking every
#     second; the other has a fixed version.
#  2. The authority starts to use a signed pointer. A new version is not
#     taken before the pointer names it.
#  3. A planned change of the bundle key: both members stay on their
#     version, and nothing warns.
#  4. The pointer goes missing: the follower says that its bundle is stale,
#     until the next renewal.
#  5. A change of the pointer key.
#  6. Both keys leak, and the attacker has the web server too: the follower
#     takes the attacker's version. The authority changes both keys and
#     signs its own offline copy: the follower gives the false version up
#     and goes back to the good one that the pointer names.
#  7. The authority stops using the pointer, and the bundle key leaks again:
#     without a pointer the follower says that its version is not trusted,
#     does not go back to the older one, and takes the next new version.
#
# Usage: scripts/rehearse-bundle-keys.sh [portitor-connector [portitor-identity [portitor-issuer]]]
#   Without paths it builds the debug binaries. The identity and issuer
#   binaries default to the ones next to the connector.
# Environment:
#   PORTITOR_TEST_OPENBAO_URL, PORTITOR_TEST_OPENBAO_TOKEN
#        an OpenBao server and a token that may do everything there
#        (docs/TESTING.md, "OpenBao"): every key of the authority is then a
#        transit key, each used with a token that has only the rights
#        docs/DEPLOYING.md gives it. Without them the keys are files.
# Needs curl, jq and openssl. Takes about a minute. Uses the ports 18560 to
# 18577. Exits non-zero at the first step that does not go as written.

set -euo pipefail
# shellcheck source=scripts/require-bash.sh
source "$(dirname "$0")/require-bash.sh"

cd "$(dirname "$0")/.."
if [[ $# -eq 0 ]]; then
  cargo build --quiet --locked -p portitor-connector -p portitor-identity -p portitor-issuer
fi
CONNECTOR=${1:-${CARGO_TARGET_DIR:-target}/debug/portitor-connector}
# used by start_identity (scripts/participants.sh)
# shellcheck disable=SC2034
IDENTITY=${2:-$(dirname "$CONNECTOR")/portitor-identity}
ISSUER=${3:-$(dirname "$CONNECTOR")/portitor-issuer}

ISSUER_ADDRESS=127.0.0.1:18560
ISSUER_MANAGEMENT=127.0.0.1:18561
FOLLOWER=127.0.0.1:18570
FOLLOWER_MANAGEMENT=127.0.0.1:18571
FOLLOWER_IDENTITY=127.0.0.1:18572
PINNED=127.0.0.1:18574
PINNED_MANAGEMENT=127.0.0.1:18575
PINNED_IDENTITY=127.0.0.1:18576
OPENBAO=${PORTITOR_TEST_OPENBAO_URL:-}

WORK=$(mktemp -d)
PIDS=()
cleanup() {
  for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null || true; done
  wait 2>/dev/null || true
  rm -rf "$WORK"
}
trap cleanup EXIT

step() { printf '\n== %s\n' "$*"; }
# shellcheck source=scripts/participants.sh
source scripts/participants.sh # fail, wait_for, start_connector, AUTHORITY

# --- keys: files, or transit keys in OpenBao ----------------------------------

# each run has its own transit mount, so runs do not meet
MOUNT=rehearsal-$(openssl rand -hex 4)

openbao_post() { # path json: as the operator
  local path=$1 body=$2
  curl -sS --fail-with-body -X POST "$OPENBAO/v1/$path" -d "$body" \
    -H "X-Vault-Token: $PORTITOR_TEST_OPENBAO_TOKEN" || fail "OpenBao: $path"
}

may_read() { # key: the line of a policy
  local key=$1
  printf 'path "%s/keys/%s" { capabilities = ["read"] }\n' "$MOUNT" "$key"
}
may_sign() { # key: the line of a policy
  local key=$1
  printf 'path "%s/sign/%s" { capabilities = ["update"] }\n' "$MOUNT" "$key"
}

openbao_token() { # name policy: a token with only this policy, in $WORK/NAME.token
  local name=$1 policy=$2
  openbao_post "sys/policies/acl/$MOUNT-$name" "$(jq -nc --arg p "$policy" '{policy: $p}')" >/dev/null
  openbao_post auth/token/create \
    "$(jq -nc --arg p "$MOUNT-$name" '{policies: [$p], no_default_policy: true, ttl: "1h"}')" |
    jq -jer .auth.client_token >"$WORK/$name.token"
}

make_key() { # name: a new signing key of the authority
  local name=$1
  if [[ -n $OPENBAO ]]; then
    openbao_post "$MOUNT/keys/$name" '{"type": "ecdsa-p256"}' >/dev/null
    openbao_token "$name" "$(may_read "$name"; may_sign "$name")"
  else
    openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$WORK/$name.pem" 2>/dev/null
  fi
}

# bundle_as key command arguments...: a `portitor-issuer bundle` command that
# signs with that key. Its output is in $WORK/report
bundle_as() {
  local key=$1 command=$2
  shift 2
  local environment=() option=(--key "$WORK/$key.pem")
  if [[ -n $OPENBAO ]]; then
    option=(--openbao-key "$key")
    environment=(PORTITOR_OPENBAO_URL="$OPENBAO" PORTITOR_OPENBAO_TOKEN_FILE="$WORK/$key.token"
      PORTITOR_OPENBAO_TRANSIT_MOUNT="$MOUNT" PORTITOR_ALLOW_HTTP=true)
  fi
  env "${environment[@]}" "$ISSUER" bundle "$command" "$@" "${option[@]}" >"$WORK/report" 2>&1
}

# the public key a command printed, as the operator copies it
printed_key() { sed -n 's/^public key ([^)]*): //p' "$WORK/report"; }

# --- the authority ------------------------------------------------------------

build_bundle() { # key folder version [content]: with `bundle build`
  local key=$1 folder=$2 version=$3 content=${4-"from the authority"}
  local input=$WORK/input
  mkdir -p "$input"
  printf '@prefix sh: <http://www.w3.org/ns/shacl#> .\n# %s, %s\n' "$version" "$content" >"$input/shapes.ttl"
  echo '{"files": [{"path": "shapes.ttl", "role": {"type": "messages"}}]}' >"$input/bundle.json"
  bundle_as "$key" build --in "$input" --out "$folder" --version "$version" \
    --profile https://example.org/rehearsal --authority "$AUTHORITY" --kid "$AUTHORITY#bundle-key" ||
    fail "bundle build $version: $(cat "$WORK/report")"
  printed_key >"$WORK/$key.jwk"
}

renew() { # pointer-key folder: with `bundle renew`
  local key=$1 folder=$2
  # two pointers of one second are equally new: as an operator does not
  # renew twice in a second, neither does this
  sleep 1
  bundle_as "$key" renew --bundles "$folder" --valid-days 7 || fail "bundle renew: $(cat "$WORK/report")"
  printed_key >"$WORK/$key.jwk"
}

sign_again() { # new-key folder version: with `bundle sign`
  local key=$1 folder=$2 version=$3
  # the public key of today, from the DID document
  curl -sf "http://$ISSUER_ADDRESS/.well-known/did.json" |
    jq -e '.verificationMethod[] | select(.id | endswith("#bundle-key")) | .publicKeyJwk' \
      >"$WORK/old-bundle-key.jwk" || fail "no bundle key in the DID document"
  bundle_as "$key" sign --bundles "$folder" --version "$version" --old-key "$WORK/old-bundle-key.jwk" ||
    fail "bundle sign $version: $(cat "$WORK/report")"
  printed_key >"$WORK/$key.jwk"
}

# The authority builds and signs in its offline folder, and gives the issuer
# copies of it (DEPLOYING, "Schema and vocabulary bundle", steps 3 and 4).
OFFLINE=$WORK/offline

publish() { # key version folder: a new version, built offline, then copied to the served folder
  local key=$1 version=$2 folder=$3
  build_bundle "$key" "$OFFLINE" "$version"
  mkdir -p "$folder"
  cp -r "$OFFLINE/$version" "$folder/"
  cp "$OFFLINE/latest.json" "$folder/latest.json"
}

# change_bundle_key new-key folder version...: steps 2 to 5 of OPERATING,
# "Changing the bundle key", without the pointer: the offline folder, signed
# again with the new key for these versions and without the others, takes its
# own place, and is copied to the folder that the issuer will serve
change_bundle_key() {
  local key=$1 folder=$2 version path
  shift 2
  cp -r "$OFFLINE" "$WORK/new"
  for path in "$WORK"/new/*/; do
    version=$(basename "$path")
    if [[ " $* " == *" $version "* ]]; then
      sign_again "$key" "$WORK/new" "$version"
    else
      rm -r "$path"
    fi
  done
  rm -r "$OFFLINE"
  mv "$WORK/new" "$OFFLINE"
  cp -r "$OFFLINE" "$folder"
}

ISSUER_PID=""
restart_issuer() { # bundle-key folder [pointer-key]: the issuer, with these settings
  local bundle_key=$1 folder=$2 pointer_key=${3-} dir=$WORK/issuer
  local keys=(PORTITOR_ISSUER_KEY_FILE="$WORK/credentials.pem"
    PORTITOR_ISSUER_BUNDLE_KEY_FILE="$WORK/$bundle_key.jwk")
  if [[ -n $OPENBAO ]]; then
    # the issuer signs with its own key and may only read the bundle key; it
    # gets no right on the pointer key
    openbao_token issuer "$(may_read credentials; may_sign credentials; may_read "$bundle_key")"
    keys=(PORTITOR_OPENBAO_URL="$OPENBAO" PORTITOR_OPENBAO_TOKEN_FILE="$WORK/issuer.token"
      PORTITOR_OPENBAO_TRANSIT_MOUNT="$MOUNT" PORTITOR_OPENBAO_KEY=credentials
      PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY="$bundle_key")
  fi
  if [[ -n $pointer_key ]]; then
    keys+=(PORTITOR_ISSUER_BUNDLE_POINTER_KEY_FILE="$WORK/$pointer_key.jwk")
  fi
  if [[ -n $ISSUER_PID ]]; then
    kill "$ISSUER_PID"
    wait "$ISSUER_PID" 2>/dev/null || true
  fi
  mkdir -p "$dir"
  env "${keys[@]}" PORTITOR_ISSUER_BUNDLE_DIR="$folder" \
    PORTITOR_PARTICIPANT_ID="$AUTHORITY" PORTITOR_BIND="$ISSUER_ADDRESS" \
    PORTITOR_ISSUER_SERVICE_URL="http://$ISSUER_ADDRESS/issuer" \
    PORTITOR_ISSUER_CREDENTIAL_DEFINITIONS_FILE="$ISSUER_CREDENTIALS" \
    PORTITOR_DB_FILE="$dir/issuer.db" PORTITOR_MANAGEMENT_BIND="$ISSUER_MANAGEMENT" \
    PORTITOR_ALLOW_HTTP=true "$ISSUER" >"$WORK/issuer.log" 2>&1 &
  ISSUER_PID=$!
  PIDS+=("$ISSUER_PID")
  wait_for "http://$ISSUER_ADDRESS/.well-known/did.json"
  # what the operator is told to look at after a restart
  if grep '"level":"ERROR"' "$WORK/issuer.log" >&2; then fail "the issuer's log has an error"; fi
}

serves() { # path: the issuer answers it
  local path=$1
  curl -sf -o /dev/null "http://$ISSUER_ADDRESS/bundles/$path"
}

# --- the members --------------------------------------------------------------

start_member() { # name address management-address identity-address version: its connector
  local name=$1 address=$2 management=$3 identity=$4 version=$5
  openssl rand -hex 32 >"$WORK/$name/management.key"
  start_connector "$name" "$(did_web "$identity")" "$address" "$identity" \
    PORTITOR_BUNDLE_URL="http://$ISSUER_ADDRESS/bundles/" PORTITOR_BUNDLE_AUTHORITY="$AUTHORITY" \
    PORTITOR_BUNDLE_VERSION="$version" PORTITOR_BUNDLE_REFRESH_SECONDS=1 \
    PORTITOR_MANAGEMENT_BIND="$management" \
    PORTITOR_MANAGEMENT_API_KEY_FILE="$WORK/$name/management.key"
  wait_for "http://$address/health"
}

bundle_runs() { # name management-address: the member's bundle runs, newest first, "outcome: summary"
  local name=$1 management=$2
  curl -sf "http://$management/v1/harvest-jobs?limit=50" \
    -H "authorization: Bearer $(cat "$WORK/$name/management.key")" |
    jq -r '.jobs[] | select(.kind == "bundle") | "   \(.outcome): \(.summary)"'
}

last_run() { # name management-address: its last bundle run
  bundle_runs "$@" | sed -n '1s/^ *//p'
}

# follower_took new old: waits until the follower has taken version NEW in
# place of OLD. It looks at every run on the page, as the next one comes a
# second later; each pair is used once in this script
follower_took() {
  local new=$1 old=$2 runs=""
  for _ in $(seq 1 100); do
    runs=$(bundle_runs follower "$FOLLOWER_MANAGEMENT") || runs=""
    if grep -F "succeeded: version $new in use (was $old)" <<<"$runs"; then return 0; fi
    sleep 0.2
  done
  fail "the follower did not take $new in place of $old, but: $runs"
}

# follower_says text...: waits until the follower's last run holds every text
follower_says() {
  local run="" text all
  for _ in $(seq 1 100); do
    run=$(last_run follower "$FOLLOWER_MANAGEMENT") || run=""
    all=yes
    for text in "$@"; do [[ $run == *"$text"* ]] || all=no; done
    if [[ $all == yes ]]; then
      echo "   follower: $run"
      return 0
    fi
    sleep 0.2
  done
  fail "the follower does not say '$*', but: $run"
}

follower_stays_on() { # version: for three more runs or so
  local version=$1
  sleep 3
  follower_says "unchanged: version $version is the newest"
}

log_lines() { # text: how many lines of the follower's log hold it
  local text=$1
  grep -cF "$text" "$WORK/follower-connector.log" || true
}

# ------------------------------------------------------------------------------

if [[ -n $OPENBAO ]]; then
  openbao_post "sys/mounts/$MOUNT" '{"type": "transit"}' >/dev/null
  echo "every key of the authority is in OpenBao, mount $MOUNT"
fi
make_key credentials
make_key bundle-1

step "1. The authority publishes v1; one member follows, one fixes the version"
publish bundle-1 v1 "$WORK/served-1"
restart_issuer bundle-1 "$WORK/served-1"
start_identity follower "$(did_web "$FOLLOWER_IDENTITY")" "$FOLLOWER_IDENTITY" 127.0.0.1:18573
start_identity pinned "$(did_web "$PINNED_IDENTITY")" "$PINNED_IDENTITY" 127.0.0.1:18577
wait_for "http://$FOLLOWER_IDENTITY/.well-known/did.json"
wait_for "http://$PINNED_IDENTITY/.well-known/did.json"
start_member follower "$FOLLOWER" "$FOLLOWER_MANAGEMENT" "$FOLLOWER_IDENTITY" latest
start_member pinned "$PINNED" "$PINNED_MANAGEMENT" "$PINNED_IDENTITY" v1
PINNED_PID=${PIDS[-1]}
follower_stays_on v1

step "2. The authority starts to use a signed pointer, then publishes v2"
make_key pointer-1
renew pointer-1 "$WORK/served-1"
restart_issuer bundle-1 "$WORK/served-1" pointer-1
publish bundle-1 v2 "$WORK/served-1"
follower_stays_on v1
renew pointer-1 "$WORK/served-1"
follower_took v2 v1

step "3. A planned change of the bundle key (OPERATING, 'Changing the bundle key')"
make_key bundle-2                                  # step 1
change_bundle_key bundle-2 "$WORK/served-2" v1 v2  # steps 2 to 5
renew pointer-1 "$WORK/served-2"                   # step 5
restart_issuer bundle-2 "$WORK/served-2" pointer-1 # step 6
for version in v1 v2; do
  serves "$version/manifest.jws" || fail "the signature of $version is not served"
done
follower_stays_on v2
[[ $(log_lines 'is not trusted') == 0 && $(log_lines 'bundle: stale') == 0 ]] ||
  fail "the follower warned during a planned change"
# the member with a fixed version restarts, and starts again on v1
kill "$PINNED_PID"
wait "$PINNED_PID" 2>/dev/null || true
start_member pinned "$PINNED" "$PINNED_MANAGEMENT" "$PINNED_IDENTITY" v1
PINNED_RUN=$(last_run pinned "$PINNED_MANAGEMENT")
[[ $PINNED_RUN == "succeeded: version v1 in use"* ]] ||
  fail "the fixed version does not start after the change: $PINNED_RUN"
echo "   pinned: $PINNED_RUN"

step "4. The pointer goes missing: stale, until the next renewal"
rm "$WORK/served-2/latest.jws"
follower_says "failed: stale:" "HTTP 404" "keeping version v2"
renew pointer-1 "$WORK/served-2"
follower_says "unchanged: version v2 is the newest"
[[ $(log_lines 'bundle: stale') == 1 ]] || fail "stale is not logged once"

step "5. A change of the pointer key (DEPLOYING, 'Signed pointer to the newest version')"
make_key pointer-2
if bundle_as pointer-2 renew --bundles "$WORK/served-2" --valid-days 7; then
  fail "a renewal with another key replaced a good pointer"
fi
cp -r "$WORK/served-2" "$WORK/served-3"
rm "$WORK/served-3/latest.jws"
renew pointer-2 "$WORK/served-3"
restart_issuer bundle-2 "$WORK/served-3" pointer-2
follower_stays_on v2
# one line is of step 4
[[ $(log_lines 'is not trusted') == 0 && $(log_lines 'bundle: stale') == 1 ]] ||
  fail "the follower warned during the change of the pointer key"

step "6. Both keys leak, and the attacker has the web server"
build_bundle bundle-2 "$WORK/served-3" evil "from the attacker"
follower_stays_on v2 # without the pointer key that is not enough
renew pointer-2 "$WORK/served-3"
follower_took evil v2
echo "   the authority answers: new keys, signed over its own offline folder"
make_key bundle-3
make_key pointer-3
change_bundle_key bundle-3 "$WORK/served-4" v1 v2
renew pointer-3 "$WORK/served-4"
restart_issuer bundle-3 "$WORK/served-4" pointer-3
follower_took v2 evil
follower_stays_on v2

step "7. Without a pointer, the bundle key leaks again"
restart_issuer bundle-3 "$WORK/served-4"
follower_stays_on v2
[[ $(log_lines 'does not use a signed pointer any more') == 1 ]] ||
  fail "the follower does not say that it follows the unsigned latest.json again"
build_bundle bundle-3 "$WORK/served-4" evil-2 "from the attacker"
follower_took evil-2 v2
make_key bundle-4
change_bundle_key bundle-4 "$WORK/served-5" v2
restart_issuer bundle-4 "$WORK/served-5"
follower_says "failed: not trusted: version evil-2" "never replaced by an older one" "keeping version evil-2"
publish bundle-4 v3 "$WORK/served-5"
follower_took v3 evil-2
follower_stays_on v3
[[ $(log_lines 'the version in use is trusted again","version":"v3"') == 1 ]] ||
  fail "the follower still warns"

printf '\nThe rehearsal went as written.\n'
