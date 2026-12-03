#!/usr/bin/env bash
# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
#
# The hdab-intermediary scenario (README.md), against the data space that
# run.sh started. Every call goes through a party's own management API.
# Lux Biobank pushes the lab's copy into the lab's bucket; the HDAB
# pushes the counts into Schuman's bucket. Exits non-zero at the first
# failed check.
#
# 1. Lux Biomedicine Lab reads Lux Biobank's catalog, takes the offer for
#    EU processors (its DataProcessorCredential) and asks for a push
#    transfer (HttpData-PUSH, ADR 0027): Lux Biobank sends the genotypes
#    to the lab connector's receiving route, which stores them in the
#    lab's own object storage (RustFS, bucket lab-genotypes). The object
#    must equal the original file. The offer for EU processors names a
#    purpose (1.4): a request with another purpose is refused. The offer
#    for access bodies is refused to the lab.
# 2. The HDAB takes the offer for access bodies (its MembershipCredential
#    role, and a purpose). Nothing is pulled.
# 3. Schuman Clinical Research is refused both of Lux Biobank's offers.
# 4. Schuman and the HDAB (health demo step 3, 1.5). The HDAB's offers
#    stay within its agreement with Lux Biobank (purpose, end), checked
#    here by the script, not by Portitor (R-39). Without a data permit
#    Schuman is refused; the HDAB's own issuer grants permit P-2026-001
#    (EHDS Art. 68) and Schuman agrees. Schuman asks for a push; only
#    then does the HDAB's pipeline pull the genotypes from Lux Biobank
#    and count, and the HDAB pushes the counts into Schuman's bucket
#    (schuman-counts). The object must equal counts.py on the genotypes
#    and hold only counts. A second push pulls again.
# 5. The lab, also a data user, has no data permit: refused. Digital Lux
#    Trust then gives it a DataPermitCredential with the same claims;
#    the HDAB trusts Digital Lux Trust for memberships only, skips it and
#    refuses. The HDAB sends nothing to Lux Biobank in this step.
# 6. Refusals: a push under the pilot offer once its end has passed;
#    after Digital Lux Trust revokes the HDAB's MembershipCredential, the
#    HDAB is out of the data space: Lux Biobank refuses it, and so does
#    Schuman's connector, so a new transfer never starts. The HDAB's
#    termination is the one message Schuman still accepts from it (TD-47,
#    fixed in 1.1), so the transfer ends TERMINATED on its own, and no
#    counts land.
# 7. The HDAB's people and scripts, with access tokens of the HDAB's
#    Keycloak (1.7, ADR 0034): the operator's token writes on the
#    connector, the identity and the issuer, and sees the dataAddress of
#    the pipeline's transfer; the reader's token reads, without
#    dataAddress, and gets 403 on every write; a service account's token
#    writes; the API key still sees everything; Lux Biobank's connector,
#    which takes its API key only, answers 401 to the HDAB's token. The
#    audit lines of the HDAB's connector and issuer name the token's iss
#    and sub.
#
# Each refused negotiation must be ended by the provider, with its
# reason (`termination`, 1.5, TD-62), so that a partner that cannot be
# reached does not pass for a refusal. Transfers keep no termination yet
# (TD-81): their refusals are found in the HDAB's log (TD-76).
#
# Environment (set by run.sh):
#   DIR        scenarios/hdab-intermediary
#   RUN        its run/ folder, with the management keys
#   PILOT_END  when the HDAB's pilot offer ends
#   LAB_S3_ACCESS_KEY, LAB_S3_SECRET_KEY
#              the keys of the lab's object storage (lab-storage)
#   SCHUMAN_S3_ACCESS_KEY, SCHUMAN_S3_SECRET_KEY
#              the keys of Schuman's object storage (schuman-storage)
#   KEYCLOAK_URL, KEYCLOAK_ISSUER
#              the HDAB's Keycloak, as scripts/keycloak-lib.sh reads them

set -euo pipefail
# shellcheck source=scripts/require-bash.sh
source "$(dirname "$0")/../../scripts/require-bash.sh"

: "${DIR:?}" "${RUN:?}" "${PILOT_END:?}" "${LAB_S3_ACCESS_KEY:?}" "${LAB_S3_SECRET_KEY:?}"
: "${SCHUMAN_S3_ACCESS_KEY:?}" "${SCHUMAN_S3_SECRET_KEY:?}" "${KEYCLOAK_URL:?}" "${KEYCLOAK_ISSUER:?}"
# shellcheck source=scripts/container-engine.sh
source scripts/container-engine.sh
COMPOSE=("${ENGINE_COMPOSE[@]}" -f "$DIR/compose.yaml")

# who is who (compose.yaml)
declare -A ISSUER_MANAGEMENT=([authority]=http://127.0.0.1:18071 [hdab-issuer]=http://127.0.0.1:18125)
declare -A IDENTITY_MANAGEMENT=([biobank]=http://127.0.0.1:18103 [lab]=http://127.0.0.1:18113
  [hdab]=http://127.0.0.1:18123 [schuman]=http://127.0.0.1:18133)
declare -A MANAGEMENT=([biobank]=http://127.0.0.1:18101 [lab]=http://127.0.0.1:18111
  [hdab]=http://127.0.0.1:18121 [schuman]=http://127.0.0.1:18131)
# shellcheck source=scripts/scenario-lib.sh
source scripts/scenario-lib.sh
# shellcheck source=scripts/keycloak-lib.sh
source scripts/keycloak-lib.sh
AUTHORITY=did:web:authority%3A8070
HDAB_ISSUER=did:web:hdab-issuer%3A8070
BIOBANK=http://biobank:8080/$DSP
BIOBANK_ID=$(participant_did biobank)
HDAB=http://hdab:8080/$DSP
HDAB_ID=$(participant_did hdab)
LAB_ID=$(participant_did lab)
GENOTYPES=https://biobank.health-lu.example/datasets/genotypes
CARRIERS=https://hdab.health-lu.example/datasets/variant-carriers
COUNTS_OFFER=variant-carriers:offer:permit-P-2026-001
ORIGINAL=examples/genotypes/genotypes.vcf
# each party's object storage (RustFS, S3 API) and the bucket its
# connector stores pushed data in (PORTITOR_PUSH_BUCKET)
declare -A S3=([lab]=http://127.0.0.1:18114 [schuman]=http://127.0.0.1:18134)
declare -A S3_KEYS=([lab]="$LAB_S3_ACCESS_KEY:$LAB_S3_SECRET_KEY"
  [schuman]="$SCHUMAN_S3_ACCESS_KEY:$SCHUMAN_S3_SECRET_KEY")
LAB_BUCKET=lab-genotypes
SCHUMAN_BUCKET=schuman-counts
# the purpose of Lux Biobank's offers and of the HDAB's, EHDS Art. 53(1)(e)
# as the DPV EHDS extension names it, and another one
PURPOSE_IRI=https://w3id.org/dpv/legal/eu/ehds#HealthcareScientificResearch
WRONG_PURPOSE_IRI=https://w3id.org/dpv/legal/eu/ehds#ImproveHealthcareEducation
# the data permit the HDAB grants Schuman: the claims of data-permits
PERMIT_CLAIMS=$(jq -nc --arg p "$PURPOSE_IRI" '{permitId: "P-2026-001", purpose: $p}')

hdab_pulls() { # how many transfers the HDAB has asked Lux Biobank for, under its one agreement
  api hdab GET /v1/transfers | jq --arg a "$(cat "$RUN/pipeline/agreement")" '[.transfers[] | select(.agreementId == $a)] | length'
}

hdab_negotiations_with_biobank() { # the HDAB's negotiations with Lux Biobank, as {state} objects
  api hdab GET /v1/negotiations | jq -c --arg id "$BIOBANK_ID" '[.negotiations[] | select(.counterPartyId == $id) | {state}]'
}

one_agreement_with_biobank() { # fails unless the HDAB has exactly one negotiation with Lux Biobank, FINALIZED
  local found
  found=$(hdab_negotiations_with_biobank)
  [[ $found == '[{"state":"FINALIZED"}]' ]] ||
    fail "the HDAB's negotiations with Lux Biobank: $found, not one FINALIZED"
  echo "the HDAB has one negotiation with Lux Biobank, FINALIZED"
}

refused_by_provider() { # what view reason: fails unless the provider ended the negotiation with a reason holding that text
  # From 1.5 a negotiation keeps the termination that ended it (TD-62):
  # this tells a refusal from a partner that could not be reached.
  local what=$1 view=$2 reason=$3
  expect "$what" "$view" TERMINATED
  jq -e --arg r "$reason" '.termination.by == "provider" and any((.termination.reason // [])[]; contains($r))' \
    <<<"$view" >/dev/null || fail "$what: not ended by the provider with \"$reason\": $(jq -c '.termination' <<<"$view")"
  echo "  the provider's reason: $(jq -r '.termination.reason | join("; ")' <<<"$view")"
}

log_count() { # service text: how many lines of that service's log hold the text
  "${COMPOSE[@]}" logs --no-color "$1" | grep -cF -- "$2" || true
}

as_token() { # token url method [body]: prints the HTTP status; the answer goes to $RUN/answer.json
  local token=$1 url=$2 method=$3
  local args=(-s -o "$RUN/answer.json" -w '%{http_code}' -X "$method" "$url" -H "authorization: Bearer $token")
  if [[ $# -gt 3 ]]; then args+=(-H 'content-type: application/json' -d "$4"); fi
  curl "${args[@]}"
}

expect_status() { # what statuses(regex) status
  local what=$1 expected=$2 status=$3
  [[ $status =~ ^($expected)$ ]] || fail "$what: expected HTTP $expected, got $status: $(head -c 400 "$RUN/answer.json")"
  echo "$what: HTTP $status"
}

audit_line() { # service jq-filter [jq args...]: prints the first audit line of the service's log that matches, or fails
  local service=$1 filter=$2 found
  shift 2
  found=$("${COMPOSE[@]}" logs --no-color --no-log-prefix "$service" |
    jq -cR "$@" "fromjson? | select(.target == \"portitor::audit\") | .fields | select($filter)" | head -1)
  [[ -n $found ]] || return 1
  echo "  $found"
}

s3() { # party method path [curl flags]: a request to that party's object storage, signed (SigV4)
  local party=$1 method=$2 path=$3
  shift 3
  curl -s -X "$method" "${S3[$party]}$path" --aws-sigv4 "aws:amz:us-east-1:s3" \
    --user "${S3_KEYS[$party]}" "$@"
}

make_bucket() { # party bucket: waits for that party's object storage, then creates the bucket
  local party=$1 bucket=$2 status
  for _ in $(seq 1 100); do
    [[ $(curl -s -o /dev/null -w '%{http_code}' "${S3[$party]}/") != 000 ]] && break
    sleep 0.2
  done
  status=$(s3 "$party" PUT "/$bucket" -o /dev/null -w '%{http_code}')
  [[ $status == 200 || $status == 409 ]] || fail "create bucket $bucket: HTTP $status"
  echo "bucket $bucket ready"
}

push() { # participant agreement: asks for a push; prints the transfer once COMPLETED or TERMINATED
  local who=$1 agreement=$2 pid
  pid=$(api "$who" POST /v1/transfers "$(jq -nc --arg a "$agreement" '{agreementId: $a, format: "HttpData-PUSH"}')" |
    jq -r '.consumerPid') || fail "$who: request a push transfer"
  until_state "$who" "/v1/transfers/$pid" 'COMPLETED|TERMINATED'
}

end_of() { # agreement-or-offer: its dateTime lteq bound, a date read as the end of that day
  jq -r '[.permission[0].constraint[] | select(.leftOperand == "dateTime" and .operator == "lteq")
    | .rightOperand][0] // "none" | if test("^[0-9]{4}-[0-9]{2}-[0-9]{2}$") then . + "T23:59:59Z" else . end' <<<"$1"
}

purpose_of() { # agreement-or-offer: its purpose (eq), or none
  jq -r '[.permission[0].constraint[] | select(.leftOperand == "purpose" and .operator == "eq")
    | .rightOperand][0] // "none"' <<<"$1"
}

within_upstream() { # upstream-agreement offer: fails if the offer is wider than the agreement
  # The limit of the roadmap (1.5): what the HDAB offers cannot be wider
  # than what Lux Biobank allowed it, in purpose, users and duration.
  # Portitor does not check it (R-39; a research ADR in 1.5): this script
  # does, from the agreement and the catalog, so that a change to one
  # of the two datasets files that breaks it fails the run. Adjust here
  # if the ADR brings a check into Portitor.
  local upstream=$1 offer=$2 id up_end end up_purpose purpose
  id=$(jq -r '.["@id"]' <<<"$offer")
  up_end=$(end_of "$upstream")
  end=$(end_of "$offer")
  up_purpose=$(purpose_of "$upstream")
  purpose=$(purpose_of "$offer")
  # duration: ISO 8601 times in UTC compare as text
  [[ $up_end == none || ($end != none && ! $end > $up_end) ]] ||
    fail "$id ends $end, after the HDAB's agreement with Lux Biobank ($up_end)"
  # purpose: the same as the agreement's, when it names one
  [[ $up_purpose == none || $purpose == "$up_purpose" ]] ||
    fail "$id has purpose $purpose, not the agreement's $up_purpose"
  # users: the agreement names none (no ODRL operand for "who the HDAB may
  # pass on to"); the HDAB's offer asks for a data permit from its issuer
  jq -e 'any(.permission[0].constraint[]; .leftOperand == "DataPermitCredential.permitId")' <<<"$offer" >/dev/null ||
    fail "$id asks for no data permit"
  echo "$id: ends $end (agreement: $up_end), purpose $purpose (agreement: $up_purpose), asks for a data permit"
}

only_counts() { # file: fails unless the file is the counts CSV and nothing else
  local file=$1
  [[ $(head -1 "$file") == "chrom,pos,ref,alt,YRI_carriers,CEU_carriers,CHB_carriers" ]] ||
    fail "$file: not the counts header: $(head -1 "$file")"
  # every row: a variant, then three counts, each 0, <5 or 5 and more
  awk -F, 'NR > 1 && (NF != 7 || $5 !~ /^(0|<5|[0-9]+)$/ || $6 !~ /^(0|<5|[0-9]+)$/ || $7 !~ /^(0|<5|[0-9]+)$/ \
    || ($5 ~ /^[0-9]+$/ && $5 > 0 && $5 < 5) || ($6 ~ /^[0-9]+$/ && $6 > 0 && $6 < 5) || ($7 ~ /^[0-9]+$/ && $7 > 0 && $7 < 5)) \
    { bad = 1 } END { exit bad }' "$file" || fail "$file: a row that is not a variant and three counts"
  # no person: no sample id and no genotype of the VCF
  if grep -q -e SYN -e '|' -e '/' "$file"; then fail "$file: holds sample ids or genotypes"; fi
}

# --- 1 ------------------------------------------------------------------------

step "1. Lux Biomedicine Lab reads Lux Biobank's catalog"
CATALOG=$(catalog lab "$BIOBANK" "$BIOBANK_ID")
jq -c '.dataset[] | {"@id", offers: [.hasPolicy[] | {"@id", constraint: .permission[0].constraint}]}' <<<"$CATALOG"

step "1. The lab takes the offer for EU processors: Lux Biobank checks its DataProcessorCredential"
VIEW=$(negotiate lab "$BIOBANK" "$BIOBANK_ID" "$GENOTYPES" "$(offer "$CATALOG" "$GENOTYPES" genotypes:offer:eu-processors)")
expect "the lab's agreement" "$VIEW" FINALIZED
LAB_AGREEMENT=$(jq -r '.agreement["@id"]' <<<"$VIEW")
jq -c '.agreement.permission[0].constraint[] | select(.leftOperand == "purpose")' <<<"$VIEW"
jq -e --arg p "$PURPOSE_IRI" \
  'any(.agreement.permission[0].constraint[]; .leftOperand == "purpose" and .operator == "eq" and .rightOperand == $p)' \
  <<<"$VIEW" >/dev/null || fail "the lab's agreement does not name the purpose $PURPOSE_IRI: $VIEW"

step "1. The lab asks with another purpose than the offer's: refused, the terms differ"
OFFER=$(offer "$CATALOG" "$GENOTYPES" genotypes:offer:eu-processors)
WRONG_PURPOSE=$(jq -c --arg p "$WRONG_PURPOSE_IRI" \
  '(.permission[0].constraint[] | select(.leftOperand == "purpose") | .rightOperand) = $p' <<<"$OFFER")
VIEW=$(negotiate lab "$BIOBANK" "$BIOBANK_ID" "$GENOTYPES" "$WRONG_PURPOSE")
refused_by_provider "the lab's request with purpose $WRONG_PURPOSE_IRI" "$VIEW" "the offer's terms differ from the catalog"

step "1. The lab's object storage (RustFS): its bucket $LAB_BUCKET"
make_bucket lab "$LAB_BUCKET"

step "1. The lab asks for a push: Lux Biobank sends the genotypes into the lab's bucket"
# Lux Biobank's data plane POSTs the file to http://lab:8080/push/$PID with
# the lab's token; the lab's connector stores it as object $PID, and Lux
# Biobank completes the transfer
VIEW=$(push lab "$LAB_AGREEMENT")
PID=$(jq -r '.consumerPid' <<<"$VIEW")
jq -c '{consumerPid, state, format, objectKey}' <<<"$VIEW"
expect "the lab's push transfer" "$VIEW" COMPLETED
[[ $(jq -r '.objectKey' <<<"$VIEW") == "$PID" ]] || fail "no objectKey: $VIEW"
[[ $(jq -r '.dataAddress' <<<"$VIEW") == null ]] || fail "a push shows a data address: $VIEW"
s3 lab GET "/$LAB_BUCKET/$(uri "$PID")" -f -o "$RUN/lab/genotypes.vcf" || fail "read the pushed object"
cmp -s "$RUN/lab/genotypes.vcf" "$ORIGINAL" || fail "the object in the lab's bucket differs from genotypes.vcf"
echo "the lab's bucket holds $LAB_BUCKET/$PID, $(wc -c <"$RUN/lab/genotypes.vcf" | tr -d ' ') bytes, equal to genotypes.vcf; transfer COMPLETED"

step "1. The lab's receiving route refuses anyone without its token: Schuman's app tries"
STATUS=$("${COMPOSE[@]}" run --rm --no-deps -q schuman-app python -c '
import sys, urllib.error, urllib.request
try:
    urllib.request.urlopen(urllib.request.Request(sys.argv[1], data=b"not Lux Biobank", method="POST"))
    print(200)
except urllib.error.HTTPError as e:
    print(e.code)' "http://lab:8080/push/$(uri "$PID")") || fail "Schuman's app did not run"
[[ $STATUS == 401 ]] || fail "the lab's receiving route answered $STATUS without a token, not 401"
echo "refused: $STATUS"

step "1. The lab asks for the offer for access bodies: refused, its role is data-user"
VIEW=$(negotiate lab "$BIOBANK" "$BIOBANK_ID" "$GENOTYPES" "$(offer "$CATALOG" "$GENOTYPES" genotypes:offer:access-body)")
refused_by_provider "the lab's request" "$VIEW" "constraint not satisfied: MembershipCredential.role"

# --- 2 ------------------------------------------------------------------------

step "2. The HDAB takes Lux Biobank's offer for access bodies: Lux Biobank checks its role"
CATALOG=$(catalog hdab "$BIOBANK" "$BIOBANK_ID")
# kept for step 7, which asks for it again
ACCESS_BODY_OFFER=$(offer "$CATALOG" "$GENOTYPES" genotypes:offer:access-body)
VIEW=$(negotiate hdab "$BIOBANK" "$BIOBANK_ID" "$GENOTYPES" "$ACCESS_BODY_OFFER")
expect "the HDAB's agreement" "$VIEW" FINALIZED
# what Lux Biobank allowed the HDAB: step 4 holds the HDAB's offers to it
UPSTREAM=$(jq -c '.agreement' <<<"$VIEW")
jq -r '.agreement["@id"]' <<<"$VIEW" >"$RUN/pipeline/agreement"
echo "the HDAB's pipeline will pull under agreement $(cat "$RUN/pipeline/agreement"),"
echo "for purpose $(purpose_of "$UPSTREAM") until $(end_of "$UPSTREAM")"
[[ $(hdab_pulls) == 0 ]] || fail "the HDAB pulled before anyone asked"
echo "the HDAB has pulled nothing"

# --- 3 ------------------------------------------------------------------------

step "3. Schuman Clinical Research asks Lux Biobank for the genotypes: both offers refused"
CATALOG=$(catalog schuman "$BIOBANK" "$BIOBANK_ID")
# the first constraint of each offer that Schuman's credentials do not meet
declare -A FAILS=([genotypes:offer:access-body]=MembershipCredential.role
  [genotypes:offer:eu-processors]=DataProcessorCredential.processing)
for id in genotypes:offer:access-body genotypes:offer:eu-processors; do
  VIEW=$(negotiate schuman "$BIOBANK" "$BIOBANK_ID" "$GENOTYPES" "$(offer "$CATALOG" "$GENOTYPES" "$id")")
  refused_by_provider "Schuman's request for $id" "$VIEW" "constraint not satisfied: ${FAILS[$id]}"
done

# --- 4 ------------------------------------------------------------------------

step "4. Schuman reads the HDAB's catalog: the counts, for holders of data permit P-2026-001"
CATALOG=$(catalog schuman "$HDAB" "$HDAB_ID")
jq -c '.dataset[] | {"@id", offers: [.hasPolicy[] | {"@id", constraint: .permission[0].constraint}]}' <<<"$CATALOG"

step "4. The HDAB's offers stay within its agreement with Lux Biobank: kept by hand, checked by this script (R-39)"
OFFERS=$(jq -c --arg d "$CARRIERS" '.dataset[] | select(.["@id"] == $d) | .hasPolicy[]' <<<"$CATALOG")
while IFS= read -r OFFER; do within_upstream "$UPSTREAM" "$OFFER"; done <<<"$OFFERS"

step "4. Schuman asks for the counts without a data permit: refused"
VIEW=$(negotiate schuman "$HDAB" "$HDAB_ID" "$CARRIERS" "$(offer "$CATALOG" "$CARRIERS" "$COUNTS_OFFER")")
refused_by_provider "Schuman's request without a permit" "$VIEW" "constraint not satisfied: DataPermitCredential.permitId"

step "4. The HDAB grants Schuman data permit P-2026-001 (EHDS Art. 68), as a credential from its own issuer"
register hdab-issuer schuman "$PERMIT_CLAIMS"
request_credentials schuman "$HDAB_ISSUER" data-permit-vc20
identity_api schuman GET /v1/credentials |
  jq -c '.[] | select(.types | index("DataPermitCredential")) | {issuer, types}'

step "4. Schuman takes the counts offer: the HDAB checks the permit"
VIEW=$(negotiate schuman "$HDAB" "$HDAB_ID" "$CARRIERS" "$(offer "$CATALOG" "$CARRIERS" "$COUNTS_OFFER")")
expect "Schuman's agreement" "$VIEW" FINALIZED
SCHUMAN_AGREEMENT=$(jq -r '.agreement["@id"]' <<<"$VIEW")
[[ $(hdab_pulls) == 0 ]] || fail "the HDAB pulled before a transfer started"
echo "the HDAB has still pulled nothing"

step "4. Schuman's object storage (RustFS): its bucket $SCHUMAN_BUCKET"
make_bucket schuman "$SCHUMAN_BUCKET"
"${COMPOSE[@]}" run --rm --no-deps -q -v "$PWD:/repo:ro" schuman-app \
  python "/repo/$DIR/pipeline/counts.py" "/repo/$ORIGINAL" >"$RUN/schuman/expected.csv" ||
  fail "counts.py on the genotypes"

step "4. Schuman asks for a push: the HDAB's pipeline pulls and counts, the HDAB pushes the counts into Schuman's bucket"
BEFORE=${EPOCHREALTIME:-}
VIEW=$(push schuman "$SCHUMAN_AGREEMENT")
if [[ -n $BEFORE ]]; then # bash 5: request to COMPLETED (the HDAB's data plane waits 30 s at most for its source)
  echo "the push took $(awk -v a="$BEFORE" -v b="$EPOCHREALTIME" 'BEGIN { printf "%.1f", b - a }') s"
fi
PID=$(jq -r '.consumerPid' <<<"$VIEW")
jq -c '{consumerPid, state, format, objectKey}' <<<"$VIEW"
expect "Schuman's push transfer" "$VIEW" COMPLETED
[[ $(jq -r '.objectKey' <<<"$VIEW") == "$PID" ]] || fail "no objectKey: $VIEW"
[[ $(hdab_pulls) == 1 ]] || fail "the HDAB did not pull once: $(api hdab GET /v1/transfers)"
s3 schuman GET "/$SCHUMAN_BUCKET/$(uri "$PID")" -f -o "$RUN/schuman/counts-1.csv" || fail "read the counts in Schuman's bucket"
cmp -s "$RUN/schuman/counts-1.csv" "$RUN/schuman/expected.csv" || fail "the counts differ from counts.py on the genotypes"
only_counts "$RUN/schuman/counts-1.csv"
echo "Schuman's bucket holds $SCHUMAN_BUCKET/$PID: $(($(wc -l <"$RUN/schuman/counts-1.csv") - 1)) variants, $(wc -c <"$RUN/schuman/counts-1.csv" | tr -d ' ') bytes, only counts; the first lines:"
head -5 "$RUN/schuman/counts-1.csv"
echo "the HDAB pulled the genotypes once, transfer $(api hdab GET /v1/transfers | jq -r '.transfers[0].state')"

step "4. A second push: the HDAB pulls again, nothing is kept"
VIEW=$(push schuman "$SCHUMAN_AGREEMENT")
expect "Schuman's second push" "$VIEW" COMPLETED
s3 schuman GET "/$SCHUMAN_BUCKET/$(uri "$(jq -r '.consumerPid' <<<"$VIEW")")" -f -o "$RUN/schuman/counts-2.csv" ||
  fail "read the second counts"
cmp -s "$RUN/schuman/counts-2.csv" "$RUN/schuman/counts-1.csv" || fail "other counts the second time"
[[ $(hdab_pulls) == 2 ]] || fail "the HDAB did not pull a second time"
echo "the same counts, a second object; the HDAB pulled twice"

step "4. Schuman also takes the pilot offer (until $PILOT_END) and has the counts pushed once"
PILOT=$(negotiate schuman "$HDAB" "$HDAB_ID" "$CARRIERS" "$(offer "$CATALOG" "$CARRIERS" variant-carriers:offer:pilot)")
expect "Schuman's pilot agreement" "$PILOT" FINALIZED
PILOT_AGREEMENT=$(jq -r '.agreement["@id"]' <<<"$PILOT")
VIEW=$(push schuman "$PILOT_AGREEMENT")
expect "a push under the pilot" "$VIEW" COMPLETED
[[ $(hdab_pulls) == 3 ]] || fail "the HDAB did not pull a third time: $(api hdab GET /v1/transfers)"
echo "the HDAB pulled three times, all under its one agreement"
one_agreement_with_biobank

# --- 5 ------------------------------------------------------------------------

step "5. The lab is a data user too, but holds no data permit: the HDAB refuses it"
# step 5 must send nothing to Lux Biobank: the counts are checked at its end
PULLS_BEFORE_5=$(hdab_pulls)
NEGOTIATIONS_BEFORE_5=$(hdab_negotiations_with_biobank)
CATALOG=$(catalog lab "$HDAB" "$HDAB_ID")
VIEW=$(negotiate lab "$HDAB" "$HDAB_ID" "$CARRIERS" "$(offer "$CATALOG" "$CARRIERS" "$COUNTS_OFFER")")
refused_by_provider "the lab's request for the counts" "$VIEW" "constraint not satisfied: DataPermitCredential.permitId"

step "5. Digital Lux Trust gives the lab a DataPermitCredential with the same claims: the wrong issuer for permits"
SKIPPED='credential from an issuer not trusted for its type skipped'
if "${COMPOSE[@]}" logs --no-color hdab | grep -F "$SKIPPED" | grep -qF "$AUTHORITY"; then
  fail "the HDAB skipped a credential from Digital Lux Trust before the lab held a permit"
fi
CLAIMS=$(jq -nc --argjson permit "$PERMIT_CLAIMS" \
  '{memberOf: "Lux health data space", role: "data-user", processing: "eu"} + $permit')
issuer_api authority PUT "/v1/participants/$(uri "$LAB_ID")" "$(jq -nc --argjson c "$CLAIMS" '{claims: $c}')" \
  >/dev/null || fail "replace the lab's claims"
echo "authority replaced lab's claims: $CLAIMS"
request_credentials lab "$AUTHORITY" data-permit-vc20
echo "the lab holds a DataPermitCredential from Digital Lux Trust"

step "5. The lab asks again: the HDAB skips the permit, as Digital Lux Trust is trusted for memberships only, and refuses"
VIEW=$(negotiate lab "$HDAB" "$HDAB_ID" "$CARRIERS" "$(offer "$CATALOG" "$CARRIERS" "$COUNTS_OFFER")")
refused_by_provider "the lab's request with Digital Lux Trust's permit" "$VIEW" \
  "constraint not satisfied: DataPermitCredential.permitId"
# an INFO line from 1.5
"${COMPOSE[@]}" logs --no-color hdab | grep -F "$SKIPPED" | grep -qF "$AUTHORITY" ||
  fail "the HDAB's log has no \"$SKIPPED\" for Digital Lux Trust: refused for another reason?"
echo "the HDAB's log: $SKIPPED (issuer $AUTHORITY)"

step "5. The HDAB refused the lab on its own: nothing was sent to Lux Biobank"
[[ $(hdab_pulls) == "$PULLS_BEFORE_5" ]] || fail "the HDAB pulled during step 5"
[[ $(hdab_negotiations_with_biobank) == "$NEGOTIATIONS_BEFORE_5" ]] ||
  fail "the HDAB negotiated with Lux Biobank during step 5: $(hdab_negotiations_with_biobank)"
echo "no new pull, no new negotiation with Lux Biobank"
one_agreement_with_biobank

# --- 6 ------------------------------------------------------------------------

step "6. The pilot ends at $PILOT_END: a new push under it is refused"
END=$(date -u -d "$PILOT_END" +%s 2>/dev/null || date -u -j -f %Y-%m-%dT%H:%M:%SZ "$PILOT_END" +%s)
WAIT=$((END - $(date +%s) + 2))
if [[ $WAIT -gt 0 ]]; then
  echo "waiting $WAIT seconds"
  sleep "$WAIT"
fi
VIEW=$(push schuman "$PILOT_AGREEMENT")
expect "a push under the ended pilot" "$VIEW" TERMINATED
# a transfer keeps no termination yet (TD-81): the HDAB's log says why it
# refused, with Schuman's process id (TD-76, an INFO line from 1.5)
PID=$(jq -r '.consumerPid' <<<"$VIEW")
"${COMPOSE[@]}" logs --no-color hdab | grep -F "transfer request is refused" | grep -qF "$PID" ||
  fail "the HDAB's log does not say it refused transfer $PID: not a refusal?"
echo "the HDAB's log: transfer request is refused (the agreement's end has passed)"

step "6. Digital Lux Trust revokes the HDAB's MembershipCredential"
CREDENTIAL=$(issuer_api authority GET "/v1/credentials?holder=$(uri "$HDAB_ID")" |
  jq -r '.[] | select(.credentialType == "MembershipCredential") | .id') || fail "list the HDAB's credentials"
issuer_api authority POST "/v1/credentials/$(uri "$CREDENTIAL")/revoke" >/dev/null || fail "revoke $CREDENTIAL"
echo "revoked $CREDENTIAL"

step "6. The HDAB is out of the data space: Lux Biobank refuses to show it its catalog"
# not api(): the problem the HDAB's management API answers must show
# that Lux Biobank refused (502, its 401 in the detail), not that it
# could not be reached
ANSWER=$(curl -sS -w '\n%{http_code}' -X POST "${MANAGEMENT[hdab]}/v1/catalog/request" \
  -H "authorization: Bearer $(cat "$RUN/hdab/management.key")" -H 'content-type: application/json' \
  -d "$(jq -nc --arg addr "$BIOBANK" --arg id "$BIOBANK_ID" --arg p "$PROTOCOL" \
    '{counterPartyAddress: $addr, counterPartyId: $id, protocol: $p}')") || fail "the HDAB's management API did not answer"
STATUS=${ANSWER##*$'\n'}
ANSWER=${ANSWER%$'\n'*}
[[ $STATUS == 502 ]] || fail "the HDAB's catalog request answered $STATUS, not 502: ${ANSWER:0:2000}"
jq -e '.detail | contains("the provider answered HTTP 401")' <<<"$ANSWER" >/dev/null ||
  fail "not a refusal by Lux Biobank: ${ANSWER:0:2000}"
echo "refused: $(jq -r '.detail' <<<"$ANSWER")"

step "6. Schuman's connector refuses the HDAB's messages too: a new push never starts, and ends"
# the HDAB's start message is refused (its MembershipCredential is
# revoked); its termination is accepted from it all the same (TD-47)
REFUSED='counter-party refused the message; terminating'
REFUSED_BEFORE=$(log_count hdab "$REFUSED")
VIEW=$(push schuman "$SCHUMAN_AGREEMENT")
expect "Schuman's push" "$VIEW" TERMINATED
# a transfer keeps no termination yet (TD-81): the HDAB's log shows that
# Schuman refused its message, not that Schuman could not be reached
# (TD-76, from 1.5)
[[ $(log_count hdab "$REFUSED") -gt $REFUSED_BEFORE ]] ||
  fail "the HDAB's log has no new \"$REFUSED\": Schuman did not refuse its message?"
echo "the HDAB's log: $REFUSED"
PID=$(jq -r '.consumerPid' <<<"$VIEW")
STATUS=$(s3 schuman GET "/$SCHUMAN_BUCKET/$(uri "$PID")" -o /dev/null -w '%{http_code}')
[[ $STATUS == 404 ]] || fail "Schuman's bucket answered $STATUS for $PID, not 404: did counts land?"
echo "the HDAB's start message was refused; its termination was accepted, so the transfer ended without Schuman's operator; no counts landed"

# --- 7 ------------------------------------------------------------------------

step "7. The HDAB's people sign in at the HDAB's Keycloak (realm hdab): what a token holds"
OPERATOR=$(keycloak_token "$RUN/keycloak" hdab operator) || fail "no access token for the HDAB's operator"
READER=$(keycloak_token "$RUN/keycloak" hdab reader) || fail "no access token for the HDAB's reader"
SCRIPTS=$(keycloak_service_token "$RUN/keycloak" hdab) || fail "no access token for portitor-scripts"
echo "header $(keycloak_header "$OPERATOR" | jq -c '{alg, typ}')"
echo "operator: $(keycloak_claims "$OPERATOR" | jq -c '{iss, aud, sub, azp, scope}')"
echo "reader: $(keycloak_claims "$READER" | jq -c '{sub, scope}')"
OPERATOR_SUB=$(keycloak_claims "$OPERATOR" | jq -r '.sub')
READER_SUB=$(keycloak_claims "$READER" | jq -r '.sub')
HDAB_MANAGEMENT=${MANAGEMENT[hdab]}

step "7. The HDAB's connector: the dataAddress of the pipeline's transfer only for the operator (management-api:edrs:read) and the API key"
PIPELINE_PID=$(api hdab GET /v1/transfers | jq -r --arg a "$(cat "$RUN/pipeline/agreement")" \
  '[.transfers[] | select(.agreementId == $a and .dataAddress != null)][0].consumerPid // empty')
[[ -n $PIPELINE_PID ]] || fail "the API key sees no pipeline transfer with a dataAddress"
echo "API key: the pipeline's transfer $PIPELINE_PID, with dataAddress"
STATUS=$(as_token "$OPERATOR" "$HDAB_MANAGEMENT/v1/transfers/$(uri "$PIPELINE_PID")" GET)
expect_status "operator: GET /v1/transfers/{consumerPid}" 200 "$STATUS"
jq -e '.dataAddress.endpoint' "$RUN/answer.json" >/dev/null || fail "the operator sees no dataAddress"
echo "  with dataAddress"
STATUS=$(as_token "$READER" "$HDAB_MANAGEMENT/v1/transfers/$(uri "$PIPELINE_PID")" GET)
expect_status "reader: GET /v1/transfers/{consumerPid}" 200 "$STATUS"
jq -e 'has("dataAddress") | not' "$RUN/answer.json" >/dev/null || fail "the reader sees the dataAddress"
echo "  without dataAddress"
STATUS=$(as_token "$READER" "$HDAB_MANAGEMENT/v1/transfers" GET)
expect_status "reader: GET /v1/transfers" 200 "$STATUS"
jq -e 'all(.transfers[]; has("dataAddress") | not)' "$RUN/answer.json" >/dev/null ||
  fail "the reader sees a dataAddress in the list"
echo "  $(jq '.transfers | length' "$RUN/answer.json") transfers, none with dataAddress"

step "7. Writes: the reader is refused (403, with the scope it lacks), the operator is let in"
STATUS=$(as_token "$READER" "$HDAB_MANAGEMENT/v1/catalog/request" POST "$(jq -nc --arg addr "$BIOBANK" \
  --arg id "$BIOBANK_ID" --arg p "$PROTOCOL" '{counterPartyAddress: $addr, counterPartyId: $id, protocol: $p}')")
# a POST that only asks a provider needs management-api:read (ADR 0034);
# the HDAB is out of the data space since step 6, so Lux Biobank refuses
# it: the HDAB answers 502, not 401 or 403
expect_status "reader: POST /v1/catalog/request (a read: let in, then refused by Lux Biobank)" 502 "$STATUS"
# the offer for access bodies, as in step 2
NEGOTIATION=$(jq -nc --arg addr "$BIOBANK" --arg id "$BIOBANK_ID" --arg d "$GENOTYPES" --argjson offer "$ACCESS_BODY_OFFER" \
  '{counterPartyAddress: $addr, counterPartyId: $id, datasetId: $d, offer: $offer}')
STATUS=$(as_token "$READER" "$HDAB_MANAGEMENT/v1/negotiations" POST "$NEGOTIATION")
expect_status "reader: POST /v1/negotiations" 403 "$STATUS"
jq -e '.detail | contains("management-api:write")' "$RUN/answer.json" >/dev/null ||
  fail "the 403 does not name the scope: $(cat "$RUN/answer.json")"
echo "  detail: $(jq -r '.detail' "$RUN/answer.json")"
STATUS=$(as_token "$OPERATOR" "$HDAB_MANAGEMENT/v1/negotiations" POST "$NEGOTIATION")
expect_status "operator: POST /v1/negotiations (management-api:write)" '20[01]' "$STATUS"
PID=$(jq -r '.consumerPid' "$RUN/answer.json")
VIEW=$(until_state hdab "/v1/negotiations/$(uri "$PID")" 'FINALIZED|TERMINATED')
echo "  the HDAB let the operator in; the negotiation ended $(state_of "$VIEW") (the HDAB is out of the data space since step 6)"

step "7. The HDAB's identity and issuer: the same roles"
STATUS=$(as_token "$READER" "${IDENTITY_MANAGEMENT[hdab]}/v1/credentials" GET)
expect_status "reader: identity GET /v1/credentials (identity-api:read)" 200 "$STATUS"
STATUS=$(as_token "$READER" "${IDENTITY_MANAGEMENT[hdab]}/v1/credential-requests" POST \
  "$(jq -nc --arg issuer "$HDAB_ISSUER" '{issuerDid: $issuer, credentialIds: ["data-permit-vc20"]}')")
expect_status "reader: identity POST /v1/credential-requests" 403 "$STATUS"
RESEARCHER=did:web:research.example
STATUS=$(as_token "$READER" "${ISSUER_MANAGEMENT[hdab-issuer]}/v1/participants" POST \
  "$(jq -nc --arg did "$RESEARCHER" --argjson claims "$PERMIT_CLAIMS" '{did: $did, claims: $claims}')")
expect_status "reader: issuer POST /v1/participants" 403 "$STATUS"
STATUS=$(as_token "$OPERATOR" "${ISSUER_MANAGEMENT[hdab-issuer]}/v1/participants" POST \
  "$(jq -nc --arg did "$RESEARCHER" --argjson claims "$PERMIT_CLAIMS" '{did: $did, claims: $claims}')")
expect_status "operator: issuer POST /v1/participants (issuer-admin-api:write)" '20[01]' "$STATUS"
STATUS=$(as_token "$SCRIPTS" "${ISSUER_MANAGEMENT[hdab-issuer]}/v1/participants/$(uri "$RESEARCHER")" DELETE)
expect_status "portitor-scripts (client credentials): issuer DELETE /v1/participants/{did}" '20[0-4]' "$STATUS"
STATUS=$(as_token "$OPERATOR" "${MANAGEMENT[biobank]}/v1/transfers" GET)
expect_status "the HDAB's operator at Lux Biobank's connector (API key only)" 401 "$STATUS"

step "7. The audit lines name the token's iss and sub; the API key still works"
ISS=$(keycloak_issuer hdab)
# shellcheck disable=SC2016 # $iss and $sub are jq's variables
audit_line hdab '.route == "/v1/negotiations" and .result < 300 and .issuer == $iss and .subject == $sub' \
  --arg iss "$ISS" --arg sub "$OPERATOR_SUB" || fail "the HDAB's connector: no audit line for the operator's negotiation"
# shellcheck disable=SC2016 # $sub is jq's variable
audit_line hdab '.result == 403 and .subject == $sub' --arg sub "$READER_SUB" ||
  fail "the HDAB's connector: no audit line for the reader's refusal"
# shellcheck disable=SC2016 # $sub is jq's variable
audit_line hdab '.dataAddress == true and .subject == $sub' --arg sub "$OPERATOR_SUB" ||
  fail "the HDAB's connector: no audit line for the operator's read of the dataAddress"
# shellcheck disable=SC2016 # $sub is jq's variable
audit_line hdab-issuer '.method == "POST" and .route == "/v1/participants" and .result < 300 and .subject == $sub' \
  --arg sub "$OPERATOR_SUB" || fail "the HDAB's issuer: no audit line for the operator's registration"
api hdab GET "/v1/transfers/$(uri "$PIPELINE_PID")" | jq -e '.dataAddress.endpoint' >/dev/null ||
  fail "the API key no longer sees the dataAddress"
echo "API key: GET /v1/transfers/{consumerPid}, with dataAddress, as before"

step "Done: two data users took the same genotypes by two roads, peer to peer (pushed into the lab's bucket) and as counts through the HDAB (pushed into Schuman's bucket, under the HDAB's data permit); the HDAB pulled only when a push started and kept nothing; roles, claims, a missing permit, a permit from the wrong issuer, an ended offer and a revoked access body were refused; the HDAB's people had the rights of their roles"
