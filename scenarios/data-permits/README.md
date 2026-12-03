<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# data-permits: the HDAB grants data permits, the holder checks them

A health data space for secondary use, the way the European Health Data
Space (EHDS, [Regulation (EU) 2025/327](https://eur-lex.europa.eu/eli/reg/2025/327/oj))
plans it, on one machine. Changes are in its [changelog](CHANGELOG.md).

## What it is about

Here the health data access body (HDAB) does not fetch or count
anything. It only grants data permits, as verifiable credentials from
its own issuer. Schuman Clinical Research holds them, and Lux Biobank
checks them itself: one offer per permit, checked when Schuman
negotiates and again at each transfer. This is way F of the
[roadmap](../../docs/ROADMAP.md#ways-to-link-data-user-hdab-and-holder-maintainer-2026-11-23),
permit-gated peer to peer.

It asks: can v1.0.0-rc.1 carry a data permit with configuration alone,
and what breaks when a data user holds several permits and one is
revoked?

### Who takes part

The organisations are made up. Each one is modelled on a Luxembourg
institution that could play the role. None of those institutions takes
part in or endorses this scenario. Luxembourg has not named its HDAB
yet, so the scenario calls it just "HDAB".

| Party | Role | Modelled on | Runs |
| --- | --- | --- | --- |
| Digital Lux Trust | The authority: issues the memberships and the HealthDCAT-AP bundle | Ministry for Digitalisation | `portitor-issuer` |
| HDAB | Health data access body: grants data permits. It needs no connector here | Luxembourg's future HDAB | `portitor-issuer` |
| Lux Biobank | Health data holder: offers the genotypes, one offer per permit | Integrated Biobank of Luxembourg (IBBL), part of LIH | `portitor-connector`, `portitor-identity` |
| Schuman Clinical Research | Data user: holds the permits and gets the genotypes | Hôpitaux Robert Schuman | `portitor-connector`, `portitor-identity` |

Digital Lux Trust gives Lux Biobank a `MembershipCredential` with the
`role` `data-holder`, and Schuman one with `data-user`. The HDAB's
issuer has its own credential definitions,
[hdab-issuer-credentials.json](hdab-issuer-credentials.json): a
`DataPermitCredential` (claims `permitId` and `purpose`) and, on
purpose, a `MembershipCredential` (step 5). Lux Biobank's connector and
Schuman's identity trust the HDAB's issuer for `DataPermitCredential`
only (`PORTITOR_TRUSTED_ISSUER_TYPES`, since 1.4).

![Deployment: data-permits on one machine](diagrams/deployment.drawio.svg)

### The data and the dataset

Lux Biobank's data are the [synthetic genotypes](../../examples/genotypes/)
in `examples/genotypes/`: no real person is in them. Its dataset
([datasets/biobank.json](datasets/biobank.json)) is in HealthDCAT-AP,
checked against the data space's release 8 bundle at start, with three
offers: one per permit (`DataPermitCredential.permitId` = `P-2026-001`,
or `P-2026-002`, and `DataPermitCredential.purpose` =
`https://w3id.org/dpv/legal/eu/ehds#HealthcareScientificResearch`, the
[DPV EHDS](https://w3id.org/dpv/legal/eu/ehds) purpose for EHDS Art.
53(1)(e), with an ODRL `purpose` constraint of the same value, until
2027-12-31), and one for access bodies (`MembershipCredential.role` =
`health-data-access-body`).

## Scope

In:

- A data permit as a credential type defined only in the HDAB issuer's
  configuration ([hdab-issuer-credentials.json](hdab-issuer-credentials.json)),
  with no code.
- Two permits held at once by one data user (maintainer, 2026-11-24),
  each with its own offer and agreement.
- Revoking a permit, and what it does to the other.
- A second trusted issuer next to the authority, trusted for data
  permits only.

Out, on purpose:

- A real permit format. The claims `permitId` and `purpose` are
  placeholders (the purpose value is a DPV EHDS IRI): EHDS Art. 68(10) lists what a permit states, and the
  template of Art. 70 is still to come. The permit's end is the
  credential's own `validUntil`.
- A secure processing environment. Schuman pulls the genotypes itself.
  The EHDS would not allow that for these data (Art. 73), so this shows
  the checks only.
- Sending the data where the permit says: that needs push transfers and
  a destination check (1.1, 1.4).

## Components tested, and why

| Component or interface | Why it is in the story |
| --- | --- |
| `portitor-issuer` (the HDAB's) | Issues the permits from configuration alone; replaces a participant's claims for a second permit (`PUT /v1/participants/{did}`, since 1.4); revokes a permit. |
| `portitor-issuer` (Digital Lux Trust) | Issues the memberships and serves the HealthDCAT-AP bundle. |
| `portitor-identity` (Schuman) | Trusts both issuers, the HDAB's for data permits only; stores both permits, presents every credential of the type asked for, reads their status lists and leaves the revoked permit out (`PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS`, since 1.4), and does not ask the HDAB's issuer for a membership. |
| `portitor-connector` as provider (Lux Biobank) | Trusts both issuers (`PORTITOR_TRUSTED_ISSUERS`), the HDAB's for data permits only (`PORTITOR_TRUSTED_ISSUER_TYPES`), reads `DataPermitCredential` claims in its offers (`PORTITOR_POLICY_CREDENTIALS`), checks them at negotiation and at each transfer: a transfer under the revoked permit is refused, as Schuman no longer presents it. That it would skip a membership from the HDAB's issuer is covered by unit tests, not by a step. |
| `portitor-connector` as consumer (Schuman) | Asks for the `DataPermitCredential` scope the offer needs, negotiates and transfers. |
| The built-in data plane (HTTP pull) | Schuman's app fetches the genotypes, checked against the original. |
| Status lists | Schuman's identity reads the HDAB issuer's list and records the permit as revoked; Lux Biobank's connector reads the same list at each check. |
| PostgreSQL (`postgres` 19) | One database and role per Portitor component, over TLS ([ADR 0029](../../docs/adr/0029-several-replicas.md)): the documented default from 1.3. A store bug that only PostgreSQL shows would show here. |
| `portitor-console`, oauth2-proxy and Keycloak (`CONSOLE=1`, 1.7, [versions](../../docs/ARCHITECTURE.md#specification-versions)) | Schuman's people sign in at Schuman's own Keycloak through oauth2-proxy, the Backend for Frontend, and act through the console with their own access token ([ADR 0034](../../docs/adr/0034-access-tokens-on-the-management-apis.md), [ADR 0035](../../docs/adr/0035-operator-console.md)): one with write scopes negotiates and transfers and sees the data address; one with read scopes sees no data address and is refused with the scope it lacks. |
| OpenBao (`openbao`, [version](../../docs/ARCHITECTURE.md#specification-versions), dev mode) | Keeps the signing keys of the two issuers and both identities in its transit engine (1.6, [ADR 0033](../../docs/adr/0033-key-custody-with-openbao.md)): one key, one least-privilege policy and one token per component. A demo setup, not production. |

## Run it

**It needs 1.4 images.** Lux Biobank's offers name a purpose, which a
connector before 1.4 does not understand: it rejects the dataset at
harvest. Steps 3 to 5 also need what 1.4 added (`PUT
/v1/participants/{did}`, the identity's status check,
`PORTITOR_TRUSTED_ISSUER_TYPES`). `compose.yaml` names the 1.4.0
release images by default. To try images built from source ([docs/TESTING.md, "Building the images locally"](../../docs/TESTING.md#building-the-images-locally);
with Podman, `podman build --format docker`):

```sh
scenarios/data-permits/run.sh portitor-connector:ci portitor-identity:ci portitor-issuer:ci
```

It needs Docker or Podman with Docker Compose, bash 4.4 or later, curl,
jq and openssl ([docs/TESTING.md, "Docker or Podman"](../../docs/TESTING.md#docker-or-podman)).
The images can be given as arguments, and `CONTAINER_ENGINE=podman`
picks Podman, as in [hdab-intermediary](../hdab-intermediary/README.md#run-it).
[run.sh](run.sh) writes the secrets into `run/`, starts the 10 containers of
[compose.yaml](compose.yaml), has Digital Lux Trust register the two
participants and issue their memberships, then runs
[steps.sh](steps.sh), the steps below. It takes about a minute.

`KEEP=1` leaves everything running, with the keys in `run/`. The
management APIs are then on `127.0.0.1`: Digital Lux Trust 18071, the
HDAB's issuer 18125, Lux Biobank 18101, Schuman Clinical Research 18131.
The key of each is in `run/<party>/management.key`. The host ports are
those of hdab-intermediary, so run one at a time.

**Keys in OpenBao (1.6).** The two issuers and both identities sign with
keys in OpenBao, and the authority's bundle key is there too ([Keys in OpenBao](../README.md#keys-in-openbao-16)).
`run.sh` starts the `openbao` service of [compose.yaml](compose.yaml).

## The operator console (1.7)

With `CONSOLE=1`, `run.sh` also starts Schuman Clinical Research's
operator console ([ADR 0035](../../docs/adr/0035-operator-console.md)):
its own Keycloak (`keycloak`, realm `schuman` from
[examples/keycloak/realm.json](../../examples/keycloak/realm.json)),
oauth2-proxy (`schuman-console-proxy`, the settings of
[examples/console/compose.yaml](../../examples/console/compose.yaml))
and the console's nginx (`schuman-console`). Schuman's connector and
identity then also take that Keycloak's access tokens. It needs 1.7
images, the console's included:

```sh
CONSOLE=1 scenarios/data-permits/run.sh portitor-connector:ci portitor-identity:ci portitor-issuer:ci portitor-console:ci
```

After the five steps, [console-check.sh](console-check.sh) goes the way
a browser goes, with curl: it signs in through oauth2-proxy as
`operator` (write scopes and `management-api:edrs:read`), reads Lux
Biobank's catalog, negotiates the offer for P-2026-002 and starts a
transfer, whose data address it sees. Then `reader` (read scopes) sees
the same transfer without `dataAddress`, and its attempts to complete
it or to ask for a credential get HTTP 403 with the scope they need.
`operator` completes the transfer. No API key is used.

With `KEEP=1` too, open <http://localhost:18141> in a browser and sign
in as `operator` or `reader`; the passwords are in
`run/keycloak/schuman/`. On the connector page, Lux Biobank's catalog is
at `http://biobank:8080/dsp/2025-1`, DID
`did:web:biobank-identity%3A8090`. Keycloak is at
<http://localhost:18150>, its admin password in
`run/keycloak/admin-password`.

The diagrams below do not show the three console containers yet.

## The steps

![The steps, as a C4 dynamic diagram](diagrams/scenario.drawio.svg)

1. **A permit.** The HDAB's issuer registers Schuman with the claims of
   permit P-2026-001, and Schuman's identity asks for the
   `DataPermitCredential`.
2. **The holder checks it.** Schuman takes Lux Biobank's offer for
   P-2026-001 and pulls the genotypes, checked against the original. The
   offer for P-2026-002 is refused: Schuman has no such permit.
3. **A second permit.** A data user may hold several permits at once.
   The HDAB replaces Schuman's claims at its issuer with those of
   P-2026-002 (`PUT /v1/participants/{did}`); Schuman stays registered
   all along. Schuman holds both, takes the second offer, and the first
   agreement still works.
4. **A revoked permit.** The HDAB revokes P-2026-001. Schuman's
   identity reads the status lists of the credentials it holds (since
   1.4, every 2 seconds here: `PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS`
   in [compose.yaml](compose.yaml)); the script waits until its
   management API shows the permit `REVOKED`. From then on the identity
   leaves the revoked permit out of its presentations, so a transfer
   under P-2026-002 works without deleting anything by hand, and a
   transfer under P-2026-001 is refused: Schuman no longer presents that
   permit. The script checks why as far as the logs tell: Lux Biobank
   answered the transfer request with 400 (Schuman's connector logs
   it; Lux Biobank logs no reason), and Lux Biobank never refused a
   presented credential (no `credential refused` in its log). Before 1.4, the revoked permit made Lux Biobank refuse every
   presentation of Schuman's permits until Schuman deleted it.
5. **Trust by type.** The HDAB's issuer would give Schuman a
   `MembershipCredential` with the role `health-data-access-body`: its
   configuration holds one on purpose. Schuman's identity trusts that
   issuer for data permits only, so it refuses to ask for the
   membership, with the reason. Without it, Lux Biobank's offer for
   access bodies refuses Schuman. This step does not show Lux Biobank's
   own `PORTITOR_TRUSTED_ISSUER_TYPES`: had Schuman held such a
   membership, its connector would skip it too, unfetched, which unit
   tests cover.

## Findings

- **An issuer trusted for permits could issue memberships too**
  ([R-48](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#r-48), fixed in 1.4):
  `PORTITOR_TRUSTED_ISSUER_TYPES` limits the HDAB's issuer to data
  permits (step 5). An issuer the setting does not name still keeps
  every type until 2.0 ([TD-74](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-74)).
  The list is configuration, so an issuer also stays trusted when its
  owner leaves the data space.
- **One revoked permit blocked all the others**
  ([TD-20](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-20), fixed in
  1.4): the data user's identity now reads the status lists of what it
  holds and stops presenting a revoked permit, within one check period
  (step 4). Until it has checked, a transfer can still be refused, and
  the data user is then told no reason.
- **One set of claims per participant at the issuer**
  ([TD-46](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-46), fixed in
  1.4): a second permit replaces the claims, and the participant stays
  registered (step 3). The issuer still keeps one set of claims at a
  time: the new claims go into the next request.
- **One offer per permit.** Lux Biobank must add an offer, by editing
  its datasets file, for each permit the HDAB grants; here both are
  written in advance.
- **The catalog shows every offer to every member**
  ([TD-13](../../docs/RISKS_AND_TECHNICAL_DEBTS.md#td-13)): every member
  sees the offers for every permit.
