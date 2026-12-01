# shellcheck shell=bash
# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
#
# The OpenBao server of a scenario (ADR 0033): the Portitor identities
# and issuers keep their signing keys in its transit engine. Sourced, not
# run, by the scenarios' run.sh.
#
# A demo setup, not production: OpenBao runs in dev mode (in memory,
# unsealed, plain HTTP), with a root token made for the run, and each
# component gets a token written once into a file. The production setup
# (TLS, OpenBao Agent renewing the token) is in docs/DEPLOYING.md, "Key
# in OpenBao". What is the same as there: one transit key per component,
# type ecdsa-p256, not exportable, and a policy per component that may
# only read its key and sign with it (no rotate, no export, no other key).
#
# The caller sets:
#   OPENBAO_EXEC  the command that runs a command in the OpenBao
#                 container, stdin passed on, as an array: for Compose
#                 ("${COMPOSE[@]}" exec -T openbao)
# The container mounts the root token at /run/secrets/openbao-root-token
# and passes it to the dev server (BAO_DEV_ROOT_TOKEN_ID); the commands
# below read it there, so it is never on a command line.
#
#   openbao_prepare DIR NAME...  writes DIR/root-token and an empty
#                                DIR/<name>.token per component (a
#                                Compose secret must exist before the
#                                services that use it are created)
#   openbao_wait                 until OpenBao answers, unsealed
#   openbao_setup DIR NAME...    the transit engine, then
#                                openbao_component_key for each NAME
#   openbao_component_key DIR NAME
#                                a key NAME, a policy NAME, a token with
#                                only that policy, written to
#                                DIR/<name>.token
#   openbao_bundle_key DIR KEY ISSUER
#                                the authority's bundle key KEY, its own
#                                transit key: ISSUER's policy may read it,
#                                and DIR/<key>-build.token may sign with it
#                                (portitor-issuer bundle build --openbao-key)
#   openbao_public_key NAME [VERSION]
#                                the PEM public key of a key version
#                                (the newest without VERSION)
#   openbao_rotate NAME          a new key version (the operator's task;
#                                the components' tokens may not)
#   openbao_key_versions NAME    the key as `bao read` gives it, JSON

OPENBAO_ADDRESS=http://127.0.0.1:8200 # inside the container

openbao_prepare() { # dir name...
  local dir=$1 name
  shift
  mkdir -p "$dir"
  # dev mode refuses a root token id with OpenBao's own "s." prefix; hex is fine
  openssl rand -hex 16 >"$dir/root-token"
  for name in "$@"; do : >"$dir/$name.token"; done
}

openbao_cli() { # bao arguments...: run as the root token, in the container
  # shellcheck disable=SC2016 # $0, $(cat ...) and $@ are for the container's shell: $0 is the address
  "${OPENBAO_EXEC[@]}" sh -c \
    'BAO_ADDR=$0 BAO_TOKEN=$(cat /run/secrets/openbao-root-token) exec bao "$@"' "$OPENBAO_ADDRESS" "$@"
}

openbao_wait() {
  for _ in $(seq 1 150); do
    # exit 0: unsealed and answering (bao status: 2 is sealed, 1 an error)
    "${OPENBAO_EXEC[@]}" bao status "-address=$OPENBAO_ADDRESS" >/dev/null 2>&1 && return 0
    sleep 0.2
  done
  echo "OpenBao did not answer" >&2
  return 1
}

openbao_setup() { # dir name...
  local dir=$1 name
  shift
  openbao_cli secrets enable transit >/dev/null || return 1
  for name in "$@"; do openbao_component_key "$dir" "$name" || return 1; done
}

openbao_component_key() { # dir name
  local dir=$1 name=$2 token
  # ecdsa-p256 (ES256); exportable and allow_plaintext_backup stay false
  openbao_cli write -f "transit/keys/$name" type=ecdsa-p256 >/dev/null || return 1
  # the policy of docs/DEPLOYING.md, "Key in OpenBao": read the key, sign with it
  openbao_policy "$name" "$name" || return 1
  # only that policy (not even "default"); 768h, the server's longest
  # time, so a run kept with KEEP=1 keeps signing for a month
  token=$(openbao_cli token create -policy="$name" -no-default-policy -ttl=768h \
    -display-name="$name" -field=token) || return 1
  printf '%s' "$token" >"$dir/$name.token"
  # the Portitor images run as user 65532 and must read it
  chmod a+r "$dir/$name.token"
  echo "OpenBao: key, policy and token for $name"
}

openbao_policy() { # policy key-to-sign [key-to-read...]: writes the policy
  local policy=$1 key=$2 read
  shift 2
  {
    printf 'path "transit/keys/%s" {\n  capabilities = ["read"]\n}\n\n' "$key"
    printf 'path "transit/sign/%s" {\n  capabilities = ["update"]\n}\n' "$key"
    for read in "$@"; do
      printf '\npath "transit/keys/%s" {\n  capabilities = ["read"]\n}\n' "$read"
    done
  } | openbao_cli policy write "$policy" - >/dev/null
}

openbao_bundle_key() { # dir bundle-key issuer
  # The authority's bundle key, its own transit key (docs/DEPLOYING.md,
  # "The bundle key in OpenBao"): one version, never rotated (TD-16). The
  # issuer's policy may also read it (its DID document lists it); a
  # token for `bundle build`, written to DIR/<bundle-key>-build.token,
  # may read it and sign with it.
  local dir=$1 key=$2 issuer=$3 token
  openbao_cli write -f "transit/keys/$key" type=ecdsa-p256 >/dev/null || return 1
  openbao_policy "$issuer" "$issuer" "$key" || return 1
  openbao_policy "$key-build" "$key" || return 1
  token=$(openbao_cli token create -policy="$key-build" -no-default-policy -ttl=1h \
    -display-name="$key-build" -field=token) || return 1
  printf '%s' "$token" >"$dir/$key-build.token"
  chmod a+r "$dir/$key-build.token"
  echo "OpenBao: bundle key $key, read by $issuer; a token for bundle build"
}

openbao_key_versions() { # name
  local name=$1
  openbao_cli read -format=json "transit/keys/$name"
}

openbao_public_key() { # name [version]
  local name=$1 version=${2-} key
  key=$(openbao_key_versions "$name") || return 1
  jq -er --arg v "$version" '.data | .keys[if $v == "" then (.latest_version | tostring) else $v end]
    | .public_key' <<<"$key"
}

openbao_rotate() { # name
  local name=$1
  openbao_cli write -f "transit/keys/$name/rotate" >/dev/null
}
