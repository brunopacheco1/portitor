<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# Scenarios

A scenario is a small data space started on one machine, a story run
against it step by step, and checks that stop at the first failure.
Each one removes everything at the end; `KEEP=1` leaves the containers
running so you can look around.

| Scenario | What it shows | Runs |
| --- | --- | --- |
| [two-party](two-party/) | A provider and a consumer: DCP, a checked catalog, contracts, a transfer, refusals | in CI, on every pull request |
| [edc-interop](edc-interop/) | Portitor and Eclipse EDC in one data space, both ways, with Gaia-X and a second issuer | in CI, on pull requests that touch it, and nightly |
| [gaiax-compliance](gaiax-compliance/) | A provider admits only Gaia-X compliant participants | in CI, on pull requests that touch it, and nightly |
| [two-data-spaces](two-data-spaces/) | One organisation in two data spaces, one connector each | by hand |
| [hdab-intermediary](hdab-intermediary/) | A health data access body (HDAB) pulls genotypes, counts, and passes on only the counts | by hand |
| [data-permits](data-permits/) | The HDAB grants data permits as credentials; the data holder checks them itself | by hand |

Each scenario stands alone: its `run.sh` starts only what that scenario
needs, and removes it at the end. What several scenarios use lives
outside them: the synthetic genotypes in
[examples/genotypes](../examples/genotypes/), the Gaia-X compliance
service in [examples/gaiax](../examples/gaiax/), and the shell helpers in
[scripts/scenario-lib.sh](../scripts/scenario-lib.sh),
[scripts/openbao-lib.sh](../scripts/openbao-lib.sh) and
[scripts/keycloak-lib.sh](../scripts/keycloak-lib.sh). The health
scenarios use the same host ports, so run one at a time.

```sh
scenarios/two-party/run.sh
scenarios/data-permits/run.sh portitor-connector:local portitor-identity:local portitor-issuer:local
```

## Keys in OpenBao (1.6)

Since 1.6 every scenario keeps the signing keys of its Portitor issuers
and identities in its own OpenBao
([ADR 0033](../docs/adr/0033-key-custody-with-openbao.md)), version in
[ARCHITECTURE](../docs/ARCHITECTURE.md#specification-versions). EDC
components keep their own keys.

- OpenBao starts first. In Compose, `run.sh` writes each token to
  `run/openbao/<service>.token`, mounted as a Compose secret.
- [scripts/openbao-lib.sh](../scripts/openbao-lib.sh) then makes in it,
  for each component, a transit key (`ecdsa-p256`, not exportable), a
  policy that may only read that key and sign with it, and a token
  with only that policy. No private key of a Portitor component is
  written to disk.
- The scenarios that build the HealthDCAT-AP demo bundle keep the
  authority's bundle key there too, as its own transit key with one
  version: `portitor-issuer bundle build --openbao-key` signs with a
  token that may only read that key and sign with it, and the issuer's
  policy may also read it (`PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY`).
- This is a demo setup, not production: OpenBao runs in dev mode (in
  memory, unsealed, plain HTTP, a root token made for the run), and
  each token is written once, not renewed by OpenBao Agent. The
  production setup is in
  [DEPLOYING, "Key in OpenBao"](../docs/DEPLOYING.md#key-in-openbao-optional).
- Images before 1.6 cannot use a key in OpenBao: name 1.6 images until
  the compose files' defaults are 1.6.

[two-party](two-party/) also changes a key in OpenBao while it runs.

## Users in Keycloak (1.7)

Since 1.7 the manual scenarios ([two-data-spaces](two-data-spaces/),
[hdab-intermediary](hdab-intermediary/), [data-permits](data-permits/))
give some organisations an identity provider: Keycloak, version in
[ARCHITECTURE](../docs/ARCHITECTURE.md#specification-versions). Their
people and scripts call the management APIs with its access tokens
([ADR 0034](../docs/adr/0034-access-tokens-on-the-management-apis.md)).
The scenarios run by CI do not start Keycloak; their tests use a local
key set. The other components, and the scenarios run by CI, still use
the management API key, which is deprecated
([STABILITY](../docs/STABILITY.md#stable-in-1x)): they log the warning at start, and
they move to access tokens before 2.0.

- One realm per organisation, from
  [examples/keycloak/realm.json](../examples/keycloak/realm.json):
  a client scope per Portitor scope (`management-api:read`,
  `management-api:write`, `management-api:edrs:read`, and the same for
  `identity-api` and `issuer-admin-api`), each with an audience mapper
  that puts its component's `PORTITOR_OAUTH2_AUDIENCE` into `aud`.
- Two demo users: `operator` (role `portitor-operator`: every scope)
  and `reader` (role `portitor-reader`: the read scopes only). A
  client scope is given to a person only when the person has one of the
  roles mapped to it. A client `portitor-scripts` (client credentials)
  has the operator's role; `portitor-console` is for the operator
  console's sign-in.
- Each manual scenario also runs an operator console for the
  organisations with a realm ([ADR 0035](../docs/adr/0035-operator-console.md)):
  oauth2-proxy in front of the `portitor-console` image. data-permits
  starts Schuman's with `CONSOLE=1`; hdab-intermediary always starts
  the HDAB's; two-data-spaces always starts three. Each scenario's
  README says where to open it; with `KEEP=1` it stays up.
  [scripts/console-lib.sh](../scripts/console-lib.sh) signs people in
  the way a browser does, for the checks.
- [scripts/keycloak-lib.sh](../scripts/keycloak-lib.sh) starts Keycloak,
  imports the realm with each component's audience and passwords made
  for the run, and gets tokens.
- A demo setup, not production: `start-dev` (in memory, plain HTTP),
  and scripts sign in as a person with the password grant (client
  `portitor-cli`; why not in production:
  [DEPLOYING, "Keycloak"](../docs/DEPLOYING.md#keycloak)). The
  production setup is in
  [DEPLOYING, "Users and roles"](../docs/DEPLOYING.md#users-and-roles).
- Images before 1.7 do not accept access tokens. Pass 1.7 image names
  to `run.sh`.

## What each scenario folder holds

- `README.md`, with these sections, in this order:
  1. **What it is about**: the story in a few lines, and the question it
     answers.
  2. **Scope**: what is in, and what is out on purpose.
  3. **Components tested, and why**: each Portitor component and
     interface the run goes through, and the reason it is in the story.
  4. **Run it**: the command, what it needs, how long it takes.
  5. **The steps**: one item per step of its script, with what is
     checked.
  6. **Findings**: what the run showed that Portitor lacks or does
     wrong, each linked to its risk or debt in
     [RISKS_AND_TECHNICAL_DEBTS](../docs/RISKS_AND_TECHNICAL_DEBTS.md).
- `diagrams/`: a C4 deployment diagram and a C4 dynamic diagram in
  sequence style, as `.drawio.svg` (draw.io opens them). A scenario on a
  shared data space shows that data space's deployment diagram.
- `CHANGELOG.md`: how the scenario changed. One entry for each change to
  what it shows or checks, newest first, with the date and the Portitor
  version it ran on. A change of Portitor alone (a new release that runs
  it unchanged) needs no entry.
- `run.sh`, which starts the data space, runs the steps and removes
  everything, and `steps.sh`, which holds the steps and their checks.
  Both take the same arguments and settings in every scenario: images
  as arguments (connector, identity, issuer), `KEEP=1`,
  `CONTAINER_ENGINE`. A scenario may add `run-local.sh` for a run
  without containers.
- Not yet: the scenarios that were tests before (edc-interop,
  gaiax-compliance, two-data-spaces) keep their steps in `run.sh`, take
  the images as `PORTITOR_IMAGE`, `PORTITOR_IDENTITY_IMAGE` and
  `PORTITOR_ISSUER_IMAGE`, and two-data-spaces runs processes, not
  containers. Each README says so.

The repository's [CHANGELOG](../CHANGELOG.md) names a new or removed
scenario; the scenario's own changelog keeps the detail.

## Planned

The [roadmap](../docs/ROADMAP.md#more-health-scenarios-maintainer-2026-11-23)
lists the scenarios to come, what each shows and the release it needs:
the HDAB as permit authority with push transfers, the HDAB negotiating
on a data user's behalf, a mixed data space with Eclipse EDC, a holder
that withdraws its dataset, a cross-border data user, a foreign issuer,
a holder without its own connector, and opt-out.
