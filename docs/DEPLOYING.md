<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# Deploying Portitor

A runbook for the operations team that deploys Portitor. Running it
afterwards is in [OPERATING](OPERATING.md). This file follows the order
of a deployment:

| Step | Component | Who runs it | Needed? |
|---|---|---|---|
| 1 | [`portitor-issuer`](#step-1-issuer-dataspace-authority-only) | Only the dataspace authority, once per dataspace | A participant never runs it. It only trusts the issuer's DID |
| 2 | [`portitor-identity`](#step-2-identity-every-participant) | Every participant | Mandatory, unless the participant uses another DCP wallet ([ARCHITECTURE](ARCHITECTURE.md#components)). It holds the participant's key and credentials |
| 3 | [`portitor-connector`](#step-3-connector-every-participant) | Every participant | Mandatory. It does not start without its identity |

Each component has a management port for its operator. The health
checks on it need no key; every other call needs the management API
key, or since 1.7 an access token of your identity provider
([Users and roles](#users-and-roles)). Set the key or the tokens on all
three: the connector needs them to show its
harvest jobs (provider) and to read catalogs, negotiate and transfer
(consumer). Never expose a management port to the Internet.

Optional inside a deployment: the authority's
[schema and vocabulary bundle](#schema-and-vocabulary-bundle),
Gaia-X ([onboarding](#gaia-x-onboarding-optional),
[compliance in policies](#gaia-x-compliance)),
[users and roles](#users-and-roles) with your identity provider,
[rate limits per client](#rate-limits-per-client) at your reverse proxy,
the [console](#console) and [traces and metrics](OPERATING.md#traces-and-metrics).

Portitor is at 0.x, the release candidate for 1.0. Read
[Known limits](#known-limits) before you expose it to partners. How to
run the demos on one machine is in [TESTING](TESTING.md#manual-tests),
not here.

## First deployment

The shortest path, in order. Each step links to its details. Example
host names: `issuer.example.com`, `identity.example.com`,
`connector.example.com`. TLS ends at your reverse proxy. Verify the
images and deploy them by digest
([rules for all three components](#rules-for-all-three-components)).
The "management key" of a component is the API key of its management
port (deprecated, removed in 2.0: use access tokens,
[Users and roles](#users-and-roles)); its readiness check is `GET /api/check/readiness` on that port.
Each component needs its own PostgreSQL database and user, made before
you deploy it ([Database](#database)).

**The dataspace authority, once.** It runs the dataspace's issuer and
decides its rules.

1. Decide the [values every participant must share](#what-the-dataspace-decides-first):
   the trusted issuer DIDs and the scope strings.
2. Deploy the [issuer](#step-1-issuer-dataspace-authority-only). Make
   its key, its [credential definitions file](#credential-definitions-file)
   a management key and its database
   ([checklist](#before-you-deploy-the-issuer)).
   Set, with values as in [Run the issuer](#run-the-issuer):
   `PORTITOR_DATABASE_URL`, `PORTITOR_DATABASE_PASSWORD_FILE`,
   `PORTITOR_PARTICIPANT_ID`, `PORTITOR_ISSUER_SERVICE_URL`,
   `PORTITOR_ISSUER_KEY_FILE`,
   `PORTITOR_ISSUER_CREDENTIAL_DEFINITIONS_FILE`,
   `PORTITOR_MANAGEMENT_API_KEY_FILE`, `PORTITOR_MANAGEMENT_BIND`.
3. Route `https://issuer.example.com` to port 8070. Check that
   `/.well-known/did.json` answers and that the readiness check passes.
4. Give participants the issuer's DID and the values of step 1.

**Each participant:**

5. Deploy the [identity](#step-2-identity-every-participant). Make its
   key, a management key, an STS client secret and its database
   ([checklist](#before-you-deploy-the-identity)); the STS is the
   identity's token service, which only your connector calls. Set,
   with values as in [Run the identity](#run-the-identity):
   `PORTITOR_DATABASE_URL`, `PORTITOR_DATABASE_PASSWORD_FILE`,
   `PORTITOR_PARTICIPANT_ID`, `PORTITOR_IDENTITY_KEY_FILE`,
   `PORTITOR_CREDENTIAL_SERVICE_URL`, `PORTITOR_STS_CLIENT_SECRET_FILE`,
   `PORTITOR_TRUSTED_ISSUERS`, `PORTITOR_MANAGEMENT_API_KEY_FILE`,
   `PORTITOR_MANAGEMENT_BIND`.
6. Route `https://identity.example.com` to port 8090, except
   `/sts/token`, which stays on the internal network. Check that
   `/.well-known/did.json` answers.
7. Send the authority your DID and your claims, the values your
   credentials will carry (for example a role), out of band. The
   authority registers them: `POST /v1/participants` on the issuer's
   management port
   ([Registering participants and issuing](#registering-participants-and-issuing)).
8. Ask the issuer for your membership credential:
   `POST /v1/credential-requests` on the identity's management port
   ([Getting a credential](#getting-a-credential)). Wait until the
   request is `ISSUED`.
9. Write your [datasets file](#datasets-file), if you offer data.
10. Deploy the [connector](#step-3-connector-every-participant)
    ([checklist](#before-you-deploy-the-connector)), with a database of
    its own. It must reach
    `https://identity.example.com`: it reads its own DID document
    there. Set, with values as in [Run the connector](#run-the-connector):
    `PORTITOR_DATABASE_URL`, `PORTITOR_DATABASE_PASSWORD_FILE`,
    `PORTITOR_PARTICIPANT_ID` (the identity's DID), `PORTITOR_PUBLIC_URL`,
    `PORTITOR_STS_URL` (with `PORTITOR_STS_ALLOW_HTTP=true` for an
    internal `http://` address), `PORTITOR_STS_CLIENT_SECRET_FILE` (the
    identity's file), `PORTITOR_TRUSTED_ISSUERS`,
    `PORTITOR_DATASETS_FILE` (or a [datasets URL](#datasets-url)),
    `PORTITOR_MANAGEMENT_API_KEY_FILE`,
    `PORTITOR_MANAGEMENT_BIND`. If the dataspace decided other scopes
    than the default, `PORTITOR_DCP_SCOPES`.
11. Route `https://connector.example.com` to port 8080. Check
    `/.well-known/dspace-version`, the readiness check, and with the
    management key the first harvest job (`GET /v1/harvest-jobs`), the
    run that loads your datasets file into the catalog.

Every other setting has a default that works. Before you go live, read
[Security](#security) and set up [backups](OPERATING.md#backup-and-restore) and
[probes](OPERATING.md#health-and-logs).

## What the dataspace decides first

DSP 2025-1 says a dataspace is based on an agreed Governance Framework
and an agreed set of Policies. DCP v1.0.1 leaves some points to that
framework or to a dataspace profile, on purpose (DCP issues
[#277](https://github.com/eclipse-dataspace-dcp/decentralized-claims-protocol/issues/277)
and [#278](https://github.com/eclipse-dataspace-dcp/decentralized-claims-protocol/issues/278)).
The dataspace authority decides them once and tells every participant.
Every participant then sets the same values:

| Left open by DCP | What the authority decides | Portitor setting |
| --- | --- | --- |
| Trusted issuers ("trust anchors" in DCP) | Which issuer DIDs are trusted for which credential types | `PORTITOR_TRUSTED_ISSUERS` (connector and identity) |
| Scope strings | The exact scopes participants send and accept. EDC needs an access part, for example `org.eclipse.dspace.dcp.vc.type:MembershipCredential:read` | `PORTITOR_DCP_SCOPES`, `PORTITOR_POLICY_CREDENTIALS`, `PORTITOR_SCOPE_TYPE_ALIASES` |
| Holder binding | Which credential types must have the presenter as subject, and how other credentials are bound | Fixed in Portitor: the subject must be the presenter, except the Gaia-X compliance credential ([Gaia-X compliance](#gaia-x-compliance), ADR 0022) |
| Gaia-X compliance (optional) | Whether offers may require it, and which compliance services are trusted. Gaia-X lists its Trust Anchors in the Gaia-X Registry | `PORTITOR_GAIAX_COMPLIANCE_ISSUERS` (provider) |
| Dataset metadata shapes (optional) | Whether dataset metadata is checked, and against which bundle | `PORTITOR_BUNDLE_URL`, `PORTITOR_BUNDLE_VERSION`, `PORTITOR_BUNDLE_AUTHORITY` ([bundle](#schema-and-vocabulary-bundle)) |

## Rules for all three components

**Images.** Pick a release tag (`X.Y.Z`) from the
[releases](https://github.com/brunopacheco1/portitor/releases). Never
deploy `latest` or a branch build. Use the same version for all the
images you run. Verify each image
([RELEASING.md](RELEASING.md#checking-a-release)), then deploy by digest
(`ghcr.io/...@sha256:...`), not only by tag:

```sh
for image in portitor-issuer portitor-identity portitor-connector; do
  cosign verify "ghcr.io/brunopacheco1/$image:X.Y.Z" \
    --certificate-identity-regexp '^https://github.com/brunopacheco1/portitor/\.github/workflows/release\.yml@refs/tags/v' \
    --certificate-oidc-issuer https://token.actions.githubusercontent.com
  gh attestation verify "oci://ghcr.io/brunopacheco1/$image:X.Y.Z" --repo brunopacheco1/portitor
done
```

**Containers.**

- **Replicas.** With PostgreSQL, run as many containers of a component
  as you need on its one database
  ([several replicas](#several-replicas)). With a SQLite file
  (deprecated), run one container per file.
- Each image runs as user `65532`, has no shell and holds only the
  binary, the CA bundle and `/data`. Only `/data` needs to be writable.
  With PostgreSQL the identity and the issuer keep nothing there, and
  the connector keeps only its bundle cache; with a SQLite file, give
  `/data` a persistent volume. Files you mount (keys, secrets, the
  datasets file) must be readable by user `65532`.
- `docker stop` (SIGTERM) stops a component cleanly; it stops taking
  requests and exits.
- Run each container with a restart policy, as the `docker run`
  examples do.
- Each binary takes no arguments, except `health`
  ([Health and logs](OPERATING.md#health-and-logs)) and, for the issuer,
  `bundle build`, `bundle renew` and `bundle sign`. Any other argument stops it with exit code 2.
- Kubernetes: with PostgreSQL, a `Deployment` with the replicas you
  need; with a SQLite file, one replica (`Deployment` with
  `strategy: Recreate`, or a `StatefulSet`) and a
  `PersistentVolumeClaim` on `/data`. Keys, secrets and the database
  password from `Secret`s mounted as files, and the
  [health checks](OPERATING.md#health-and-logs) as probes. Put only the public port
  in an `Ingress`, never the management port. There is no Helm chart
  yet.

**Ports and TLS.** Each component has a public port and a management
port. Both speak plain HTTP: TLS ends at your reverse proxy or load
balancer ([ADR 0026](adr/0026-tls-termination.md)). Each service needs
its own host name, or its own port ([STABILITY](STABILITY.md)).

| Component | Public port (through your HTTPS proxy) | Management port (internal only) |
|---|---|---|
| issuer | 8070 | 8071 |
| identity | 8090, except `/sts/token` (internal; or its own internal port with `PORTITOR_STS_BIND`) | 8091 |
| connector | 8080 | 8081 |

The management port is always bound. It serves the health checks
without a key, and the management API with its key. **Never publish
it**: keep it on the host's loopback or an internal network, never on
the public proxy.

**Clock.** Tokens, credentials and offer constraints such as a date
limit are checked against the host clock (ADR 0009). With several
replicas, the leases in the database use each host's clock too
([several replicas](#several-replicas)). Keep it synchronised (NTP); a
container uses the host's clock.

### Database

Each component keeps its state in a database: PostgreSQL, or a SQLite
file, which is deprecated since 1.3 and removed in 2.0
([ADR 0029](adr/0029-several-replicas.md)). Use PostgreSQL for a new
deployment.

**PostgreSQL versions.** 16 to 19. CI tests 16 and 19.

**One database per component.** The issuer, the identity and the
connector each need their own database and user. A participant with
two connectors ([two data spaces](#two-data-spaces)) gives each its
own. A component refuses a database that holds another component's
tables (`this database holds the schema of portitor-identity; give
portitor-connector a database of its own`).

**User rights.** The user owns its database: at start the component
creates and changes its tables there (migrations, forward only). It
needs no other right: not superuser, not `CREATEDB`. For example, in
`psql` as an administrator:

```sql
CREATE ROLE portitor_connector LOGIN;
\password portitor_connector
CREATE DATABASE portitor_connector OWNER portitor_connector;
```

**URL and password.** `PORTITOR_DATABASE_URL` is a PostgreSQL URI, in
the form libpq reads:
`postgresql://portitor_connector@db.internal:5432/portitor_connector?sslmode=verify-full`.
It must name a user, a host and a database. The password goes only in
a file, named by `PORTITOR_DATABASE_PASSWORD_FILE` (one line; a line
break at its end is dropped). These stop the start: a URL that holds a
password, a password file without a URL, an empty password file, and
both `PORTITOR_DATABASE_URL` and `PORTITOR_DB_FILE` set. Portitor logs
in with the password; with SCRAM-SHA-256, PostgreSQL's default, it
does not use channel binding.

**TLS.** Set with `sslmode` in the URL:

| `sslmode` | What Portitor does |
|---|---|
| missing, `verify-full`, `verify-ca`, `require` | TLS. The server's certificate must chain to a trusted CA **and** name the host of the URL. Portitor checks the host name also for `verify-ca` and `require`, which libpq does not |
| `disable` | No TLS. Only on a private network you trust, for example a database next to the container on one host |
| `prefer`, `allow` | Refused: they fall back to plain text without saying so |

The trusted CAs are set with `sslrootcert`, as in libpq:

| `sslrootcert` | The server's certificate must chain to |
|---|---|
| missing | a CA of the image, or of `SSL_CERT_DIR` and `SSL_CERT_FILE` ([Private CAs](#private-cas)). libpq would read `~/.postgresql/root.crt` instead, which a container does not have |
| `system` | the same: a CA of the image, `SSL_CERT_DIR` or `SSL_CERT_FILE` |
| a PEM file | a CA in that file, **and no other** |

For a database with a certificate from a private CA, add
`sslrootcert=<PEM file>` to the URL and mount that file read-only.

**Timeouts.** Each can be set in the URL as libpq reads it; without
it, Portitor's default applies:

| URL parameter | Default | What it limits |
|---|---|---|
| `connect_timeout` (seconds) | 10 | Connecting. `0`: no limit |
| `options=-c%20statement_timeout%3D<time>` | `30s` | How long one statement runs on the server, as long as a lease ([Several replicas](#several-replicas)) |
| `tcp_user_timeout` (milliseconds) | 30000 | How long sent data may stay unacknowledged before the connection is closed. `0`: the system's default |
| `keepalives_idle`, `keepalives_interval` (seconds) | 15, 5 | When TCP starts to check an idle connection, and how often |

With these, a connection to a server that went away without closing
it (a failover, a network cut) is closed within about 30 seconds,
instead of the system's two hours. On top of them, a call that has no
answer after 40 seconds fails, and its connection is closed and
replaced. The statement timeout goes to the server as the `options`
startup parameter; a pooler in front of PostgreSQL must pass it on
(PgBouncer refuses it unless `ignore_startup_parameters` names it, and
then drops it: only the 40-second limit is left).

**In Docker Compose.** The scenarios run one PostgreSQL container for
all components, each with its own database and role
([scenarios/two-party/compose.yaml](../scenarios/two-party/compose.yaml)).
[examples/postgres/init-databases.sh](../examples/postgres/init-databases.sh)
makes the roles and databases when the server's data folder is new,
with the passwords from secret files. For a connector, in short:

```yaml
services:
  database:
    image: docker.io/library/postgres:19.0-alpine3.25@sha256:<digest>
    # TLS: PostgreSQL reads its key only when its own user owns it
    entrypoint: ["/bin/sh", "-c", "install -m 600 -o postgres -g postgres /run/secrets/database-server-key /var/lib/postgresql/server.key && exec docker-entrypoint.sh \"$$@\"", "--"]
    command: ["postgres", "-c", "ssl=on", "-c", "ssl_cert_file=/run/secrets/database-server-cert",
              "-c", "ssl_key_file=/var/lib/postgresql/server.key"]
    environment:
      POSTGRES_PASSWORD_FILE: /run/secrets/database-admin-password
      PORTITOR_DATABASES: portitor_connector   # one role and database per name
    secrets: [database-server-cert, database-server-key, database-admin-password,
              portitor-connector-database-password]
    volumes:
      - ./init-databases.sh:/docker-entrypoint-initdb.d/portitor.sh:ro
      - database-data:/var/lib/postgresql
    healthcheck:
      test: ["CMD", "pg_isready", "-h", "127.0.0.1", "-U", "postgres"]
  connector:
    image: ghcr.io/brunopacheco1/portitor-connector@sha256:<digest>
    environment:
      PORTITOR_DATABASE_URL: postgresql://portitor_connector@database:5432/portitor_connector?sslmode=verify-full&sslrootcert=/run/secrets/database-ca
      PORTITOR_DATABASE_PASSWORD_FILE: /run/secrets/portitor-connector-database-password
      # and the settings of "Run the connector"
    secrets: [database-ca, portitor-connector-database-password]
    depends_on:
      database: {condition: service_healthy}
secrets:
  database-ca: {file: /srv/portitor/database/ca.pem}
  database-server-cert: {file: /srv/portitor/database/server.pem}   # names the host "database"
  database-server-key: {file: /srv/portitor/database/server.key}
  database-admin-password: {file: /srv/portitor/database/admin-password}
  portitor-connector-database-password: {file: /srv/portitor/database/portitor-connector-password}
volumes:
  database-data:
```

The password file of `<name>` is mounted as
`/run/secrets/<name>-database-password`, with `_` written `-`. Back up
the `database-data` volume ([OPERATING](OPERATING.md#backup-and-restore)).
The demo makes a test CA for each run (`scripts/demo-database.sh`); use
your own CA's certificate for the server.

<a id="several-replicas"></a>
**Several replicas.** Run as many containers of a component as you
need, all with the same settings and the same database, behind your
proxy or load balancer. Any container serves any request; no sticky
sessions. The processes share the work through the database: each
takes a lease of 30 seconds on what it runs (a message to send, a push,
a scheduled job), and another process takes the work over when a
container dies. So:

- keep the hosts' clocks in sync (NTP, "Clock" in
  [Rules for all three components](#rules-for-all-three-components)): a
  host whose clock runs ahead takes leases over too early;
- a suspension or termination that reaches one container cuts a
  download or a push running on another within 5 seconds;
- replicas that start together migrate the database once, under a
  lock; the others wait for it;
- the connector's bundle cache folder stays per container
  (`PORTITOR_BUNDLE_CACHE_DIR`); the bundle version in use is in the
  database. The container that takes a new version records it there,
  and the others move to it within 5 seconds (from their own cache
  folder, or downloaded from the authority). Give all containers the
  same bundle settings: a fixed `PORTITOR_BUNDLE_VERSION` is used as
  set, whatever the database records;
- the catalog and each dataset are read from the database on each
  request, so a harvest that one container ran is served by every
  container at once;
- each process opens at most 10 connections to the database. Allow for
  that in the server's `max_connections`.

**SQLite (deprecated).** Without `PORTITOR_DATABASE_URL`, a component
uses the SQLite file `PORTITOR_DB_FILE` (default in
[Settings of every component](#settings-of-every-component)), and logs
at start: `SQLite is deprecated since 1.3 and is removed in 2.0`. One
process per file: a second process on the same file refuses to start,
with `the SQLite file ... is in use by another process`. The process
that uses the file holds a lease row in it, renewed every 10 seconds
and removed when it stops; after a crash, or a stop during a harvest run
that takes longer than 5 seconds, a new process can start once
the lease has ended, at most 30 seconds later.
No tool copies a SQLite file into PostgreSQL, and none is planned
(maintainer, 2026-11-27; [TD-59](RISKS_AND_TECHNICAL_DEBTS.md#td-59)).
Moving to PostgreSQL starts from an empty database; see
[OPERATING](OPERATING.md#from-sqlite-to-postgresql).

### Settings of every component

All configuration is by environment variable. For every `PORTITOR_*`
setting: spaces around a value are dropped, and an empty value means
"not set" (a required setting then stops the start, an optional one
takes its default). A switch is `true` or `false`, in any letter case. A
comma-separated list that is set must name something, and an item may
be at most 4096 bytes. A value that
breaks these rules, or is outside a setting's range, stops the start.

All three components read the settings below. Each component's own
settings are in its step.

| Variable | Default | Meaning |
|---|---|---|
| `PORTITOR_PARTICIPANT_ID` | none (**required**) | The component's `did:web` DID. The identity and the connector of one participant share it; the issuer has its own |
| `PORTITOR_BIND` | `0.0.0.0:8070` issuer, `0.0.0.0:8090` identity, `0.0.0.0:8080` connector | Address of the public port |
| `PORTITOR_MANAGEMENT_BIND` | `127.0.0.1:8071` issuer, `127.0.0.1:8091` identity, `127.0.0.1:8081` connector | Address of the management port |
| `PORTITOR_MANAGEMENT_API_KEY_FILE` | none (management API off) | File with the management API key, at least 32 characters (`openssl rand -hex 32`). Deprecated, removed in 2.0: use access tokens ([STABILITY](STABILITY.md#stable-in-1x), [Users and roles](#users-and-roles)) |
| `PORTITOR_OAUTH2_ISSUER`, `PORTITOR_OAUTH2_JWKS_URL`, `PORTITOR_OAUTH2_AUDIENCE`, `PORTITOR_OAUTH2_JWKS_CACHE_SECONDS` | none (tokens off) | Since 1.7. Access tokens of your identity provider on the management API, beside the key ([Users and roles](#users-and-roles)) |
| `PORTITOR_DB_FILE` | `/data/portitor-issuer.db`, `/data/portitor-identity.db`, `portitor.db` (connector; `/data/portitor.db` in its image) | The SQLite file, one process per file. Deprecated since 1.3; not together with `PORTITOR_DATABASE_URL` ([Database](#database)) |
| `PORTITOR_DATABASE_URL` | none (the SQLite file) | Since 1.3. PostgreSQL to keep the component's state in, as `postgresql://user@host:5432/database?sslmode=verify-full`, without the password; not together with `PORTITOR_DB_FILE` |
| `PORTITOR_DATABASE_PASSWORD_FILE` | none | Since 1.3. File with the PostgreSQL password, only with `PORTITOR_DATABASE_URL` |
| `PORTITOR_MAX_REQUEST_BYTES` | `2097152` (2 MiB) | Largest request body on the public port, `1` to `67108864` (64 MiB) |
| `PORTITOR_MANAGEMENT_MAX_REQUEST_BYTES` | `2097152` (2 MiB) | The same for the management port |
| `PORTITOR_ALLOW_HTTP` | `false` | `true` allows plain `http://` for the addresses partners give, and for `PORTITOR_OPENBAO_URL` (tests only). **Never in production** |
| `PORTITOR_DID_CACHE_SECONDS` | `300` | How long a resolved DID document is reused, `0` to `3600` ([DID document cache](#did-document-cache)) |
| `PORTITOR_BLOCK_INTERNAL_ADDRESSES` | `false` | Since 1.4. `true` refuses internal addresses (loopback, private, link-local and others) in URLs a partner chooses, since 1.8 also in providers' addresses ([Internal addresses](#internal-addresses)) |
| `PORTITOR_INTERNAL_ADDRESSES_ALLOWED` | none | Since 1.4. Comma-separated host names, IP addresses and IP networks (`10.1.0.0/16`) allowed although internal; only with the block on |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | none (no traces or metrics) | Base URL of your OTLP/HTTP receiver ([OPERATING](OPERATING.md#traces-and-metrics), with the other `OTEL_*` variables) |
| `RUST_LOG` | `info` | Log level; `debug` only while diagnosing |
| `SSL_CERT_DIR`, `SSL_CERT_FILE` | the image's CA bundle | Only to trust a private CA ([Private CAs](#private-cas)) |

- Leave `PORTITOR_BIND` and the two size limits at their defaults.
- Management port: in a container set `0.0.0.0:<port>` and publish it
  only on an internal interface; the default is unreachable from outside
  the container. If the port is taken, the component does not start. A
  missing, unreadable or too short key file stops the start. Without a
  key the port serves only the health checks.
- A request body over the limit gets HTTP 413. Some routes have a lower
  fixed limit ([Security](#security)).
- `PORTITOR_ALLOW_HTTP` covers consumers' callbacks, providers,
  `did:web` DIDs, credential services, status lists, the STS, the
  bundle URL and the datasets URL. It is for development and tests.

### Private CAs

Each image carries Mozilla's CA certificate bundle (from Debian,
MPL-2.0) to verify the `https://` addresses it calls. Partners' TLS
certificates must chain to a CA in that bundle, or to a private CA you
add.

To trust a private CA (for example on a private network) or a
self-signed certificate in a test environment, mount its PEM file into
a folder and set `SSL_CERT_DIR` to the image's folder plus yours, for
example `-v "$PWD/my-ca:/ca:ro" -e SSL_CERT_DIR=/etc/ssl/certs:/ca`.
When `SSL_CERT_DIR` or `SSL_CERT_FILE` is set, only those locations are
used, so keep `/etc/ssl/certs` in the list. The peer's certificate must
still name the host that is called. Certificate checks cannot be turned
off.

### DID document cache

Every component resolves other parties' `did:web` DIDs (the connector:
callers, credential issuers and the bundle authority; the identity:
callers and issuers; the issuer: holders). It reuses a fetched document
for `PORTITOR_DID_CACHE_SECONDS`, in memory. Set the same value on all
your components. Since 1.8 the bundle authority's document is not reused:
each check of the bundle reads it anew.

- **The trade-off.** A key that its owner removed, for example after a
  leak, is still accepted until the document is fetched again; a new
  key is refused for as long. With `0` a change is seen at once, at the
  cost of one fetch more per caller and per credential issuer on every
  DSP request, and no answer at all while a partner's DID host is down.
- At most 1,000 documents are kept. A lookup that failed is never
  kept. A restart empties the cache.
- A partner that must drop a leaked key at once should tell you; then
  restart your components, or set a low value.

### Internal addresses

Since 1.4 ([R-17](RISKS_AND_TECHNICAL_DEBTS.md#r-17)). A partner
chooses some URLs your components call: a consumer's callback address,
a caller's DID document and credential service, status lists, a push
endpoint, a holder's credential service. Since 1.8 this includes the address of a
provider, which a registry may have named
([ADR 0042](adr/0042-dataspace-registry.md), decision 10). With
`PORTITOR_BLOCK_INTERNAL_ADDRESSES=true`, a call to such a URL is
refused when its host's address is internal: not globally reachable
in IANA's special-purpose address registries
([IPv4](https://www.iana.org/assignments/iana-ipv4-special-registry),
[IPv6](https://www.iana.org/assignments/iana-ipv6-special-registry)),
multicast or broadcast. That is loopback (`127.0.0.0/8`, `::1`),
private (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `fc00::/7`),
link local (`169.254.0.0/16`, `fe80::/10`), shared address space
(`100.64.0.0/10`, used by Kubernetes and carrier NAT), `0.0.0.0/8` and
`::`, `192.0.0.0/24`, benchmarking (`198.18.0.0/15`), documentation,
`240.0.0.0/4` with `255.255.255.255`, multicast (`224.0.0.0/4`,
`ff00::/8`), site local (`fec0::/10`) and `64:ff9b:1::/48`. An IPv6
address that carries an IPv4 address (mapped `::ffff:`, compatible
`::a.b.c.d`, NAT64 `64:ff9b::/96`, 6to4 `2002::/16`, Teredo) counts as
that IPv4 address. The host name is resolved first, also when it is a
number such as `2130706433`, and the address checked is the one the
call uses.

- Off by default in 1.x, so a 1.3 setup starts unchanged. It will be on
  by default in 2.0 ([ROADMAP](ROADMAP.md#for-20)). A component with
  the block on says so in its log at start. A wrong value of either
  setting stops the start.
- Partners on your own network (a Compose demo, a test) go into
  `PORTITOR_INTERNAL_ADDRESSES_ALLOWED`: host names as written in the
  URL, IP addresses, or networks such as `10.1.0.0/16`. The list holds
  for every call to that host, whoever chose the URL and whatever the
  port. So name single hosts rather than networks.
- **When you upgrade to 1.8** with the block on, first add the hosts of
  the providers on your own network, as in the `counterPartyAddress` you
  negotiate with. Without the entry, messages to such a provider are
  refused: a running negotiation or transfer ends at the next message,
  and the provider is not told. A provider on a public address needs no
  entry.
- Checked, because another party chooses the URL or serves the
  document it comes from:
  - connector: consumers' callback addresses (as provider), callers'
    and credential issuers' DID documents, callers' credential
    services, status lists, push endpoints and, since 1.8, the provider
    address given to the management API (negotiations, transfers and
    catalog requests as consumer);
  - identity: callers' and issuers' DID documents, issuers' metadata
    and credential request addresses, and the status lists of the
    credentials it holds;
  - issuer: holders' DID documents and credential services.
- So a trusted issuer on your own network needs an entry too: its DID
  document is fetched like any other party's.
- URLs you choose are never checked: your own DID document, your STS,
  your data sources (`portitor:source`), your object storage, the
  datasets URL, the bundle URL and the authority's DID, the Gaia-X compliance service and its DID,
  the OTLP receiver and the database.
- A refused call is not sent, and counts as a partner that cannot be
  reached: the connector's outbox tries it as often as any failed send,
  then ends the negotiation or transfer. The error in your log names the
  host, the address and `PORTITOR_INTERNAL_ADDRESSES_ALLOWED`; the
  partner is told only that its address is not allowed.
- Keep the egress firewall ([Security](#security)): the block is a
  second line.

## Step 1: issuer (dataspace authority only)

The issuer issues and revokes the dataspace's credentials with the
Decentralized Claims Protocol v1.0.1, section 6 (ADR 0018): participants'
identities ask it for credentials, it delivers them to their Storage API,
and verifiers read its status lists. **One issuer per dataspace, run by
the dataspace authority.** Participants do not run it; they only trust its
DID. A participant's operations team can skip to
[step 2](#step-2-identity-every-participant).

### Before you deploy the issuer

- [ ] **Host.** Never on a participant's host, next to a connector or an
  identity: the issuer key admits anyone to the dataspace. Give it its
  own host or cluster and network zone, reached only through your HTTPS
  proxy.
- [ ] **DID.** A `did:web` DID, for example
  `did:web:issuer.example.com`, whose document this component serves.
- [ ] **Key.** One P-256 private key, unencrypted PKCS#8 PEM, mounted
  read-only:
  `openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out issuer-key.pem`.
  It signs every credential and status list of the dataspace: it is the
  dataspace's root of trust.
- [ ] **Key backup.** An encrypted copy offline, apart from the database
  backups, with access for at least two people. Keep the public key too
  (`openssl pkey -in issuer-key.pem -pubout`). Without the key the
  issuer can neither issue nor revoke. What to do with a lost or a
  leaked key is in
  [OPERATING](OPERATING.md#rotating-a-key).
- [ ] **Credential definitions.** The
  [file](#credential-definitions-file) that lists what the issuer can
  issue.
- [ ] **Management API key.** `openssl rand -hex 32`, mounted as a
  file. It registers participants and revokes credentials, so guard it
  like the issuer key.
- [ ] **Database.** A PostgreSQL database and user for the issuer
  ([Database](#database)): participants, requests, issued credentials,
  status lists and the outbox. Losing it loses the revocation state;
  back it up, apart from the key backup.
- [ ] **Network.** Inbound, through your proxy: the DID document, the
  issuer service, the status lists and the bundles. Outbound:
  participants' DID documents and Storage APIs (`https://`), and its
  database.

### Issuer settings

Besides the [settings of every component](#settings-of-every-component):

| Variable | Default | Meaning |
|---|---|---|
| `PORTITOR_ISSUER_SERVICE_URL` | none (**required**) | Public base URL of the issuer service, for example `https://issuer.example.com/issuer` |
| `PORTITOR_ISSUER_KEY_FILE` | none (**required**, unless the key is in OpenBao) | The PEM key. Since 1.6 the key may be in OpenBao instead, with the same settings as the identity ([Key in OpenBao](#key-in-openbao-optional)); then this must not be set |
| `PORTITOR_ISSUER_CREDENTIAL_DEFINITIONS_FILE` | none (**required**) | The [credential definitions file](#credential-definitions-file) |
| `PORTITOR_ISSUER_RETIRED_KEY_FILES` | none | Only during a key change: the old **public** keys, comma-separated paths ([Rotating a key](OPERATING.md#rotating-a-key)) |
| `PORTITOR_ISSUER_MAX_ACTIVE_PER_HOLDER` | `10` | The most credentials of one definition a participant may hold that are neither revoked nor expired |
| `PORTITOR_ISSUER_BUNDLE_KEY_FILE` | none | With a bundle: the **public** bundle key, as a JWK or a PKCS#8 PEM |
| `PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY` | none | Since 1.6, with a bundle key in OpenBao: the name of its transit key, in the same OpenBao as the issuer's key ([The bundle key in OpenBao](#the-bundle-key-in-openbao)). Needs `PORTITOR_OPENBAO_URL`; never with `PORTITOR_ISSUER_BUNDLE_KEY_FILE`, never the same name as `PORTITOR_OPENBAO_KEY` |
| `PORTITOR_ISSUER_BUNDLE_POINTER_KEY_FILE` | none | Since 1.8, with a [signed pointer](#signed-pointer-to-the-newest-version-optional): its **public** key, only as the JWK that `bundle renew` prints. Needs a bundle key |
| `PORTITOR_ISSUER_BUNDLE_DIR` | none | With a bundle: the folder of built bundles |

- The issuer service URL is written into the DID document
  (`IssuerService`). The status lists are served under it
  (`/status-lists/vc11`, `/status-lists/vc20`) and every credential
  points there, so **never change it** once credentials are issued.
- The DID document is served at the path the issuer's DID gives.
- A request beyond `PORTITOR_ISSUER_MAX_ACTIVE_PER_HOLDER` ends
  `REJECTED`. The limit keeps one participant from filling a status
  list (131,072 positions).
- The bundle key is listed in the DID document as `<did>#bundle-key`
  under `assertionMethod`. Give the public JWK that `bundle build`
  prints, so the private key stays offline, or the bundle key's transit
  key in OpenBao. The start fails if it is the credential key. The
  bundle folder is served read only at
  `GET /bundles/{version}/{path}`, and its `latest.json` at
  `GET /bundles/latest.json`.
- Since 1.8 the pointer key is listed as `<did>#bundle-pointer-key`, with
  no verification relationship, so it can sign no credential. The start
  fails if the file cannot be read or holds another key of the issuer
  (while OpenBao does not answer, only the log says so, later).
  The pointer is served at `GET /bundles/latest.jws`.

### Credential definitions file

The credential definitions file (ADR 0018):

```json
[
  {"id": "membership-vc20", "credentialType": "MembershipCredential",
   "credentialSchema": "https://issuer.example.com/schemas/membership-credential.json",
   "profile": "vc20-bssl/jwt", "validityDays": 365, "claims": ["role"]}
]
```

| Field | Required | Meaning |
|---|---|---|
| `id` | yes | what holders ask for (it appears in the issuer metadata); must stay the same across restarts, and be unique in the file |
| `credentialType` | yes | the credential type, for example `MembershipCredential` |
| `credentialSchema` | yes | the URL of the JSON schema of the credential's `credentialSubject` (DCP v1.0.1, 6.6.2): an absolute `http://` or `https://` URL. The issuer publishes it in its metadata and does nothing else with it: it does not fetch it and does not check credentials against it |
| `profile` | yes | `vc11-sl2021/jwt` or `vc20-bssl/jwt` |
| `validityDays` | yes | how long an issued credential is valid, `1` to `3650` |
| `claims` | no | the participant claims copied into `credentialSubject`; a claim the participant lacks is left out. Not `id` |

Any other field, a missing required one, or a value outside these rules
stops the start, with a line that names the entry, for example
`PORTITOR_ISSUER_CREDENTIAL_DEFINITIONS_FILE: credential definitions:
"membership-vc20": credentialSchema is required (the URL of the
credential's schema)`.

The issuer metadata (`GET <issuer service>/metadata`) lists each entry
with `offerReason: "reissue"`. DCP's schema requires the property there;
it does not mean the issuer is offering anything (ADR 0018).

### Run the issuer

Docker (keys and secrets as read-only mounts; the management port is
published on the host's loopback only; `db.internal` is your
PostgreSQL server, [Database](#database)):

```sh
docker run -d --name portitor-issuer --restart unless-stopped \
  -p 8070:8070 \
  -p 127.0.0.1:8071:8071 \
  -v /srv/portitor/issuer-db-password:/run/secrets/db-password:ro \
  -e PORTITOR_DATABASE_URL='postgresql://portitor_issuer@db.internal:5432/portitor_issuer?sslmode=verify-full' \
  -e PORTITOR_DATABASE_PASSWORD_FILE=/run/secrets/db-password \
  -v /srv/portitor/issuer-key.pem:/run/secrets/issuer-key.pem:ro \
  -v /srv/portitor/issuer-credentials.json:/issuer-credentials.json:ro \
  -v /srv/portitor/issuer-management-key:/run/secrets/issuer-management-key:ro \
  -e PORTITOR_PARTICIPANT_ID=did:web:issuer.example.com \
  -e PORTITOR_ISSUER_SERVICE_URL=https://issuer.example.com/issuer \
  -e PORTITOR_ISSUER_KEY_FILE=/run/secrets/issuer-key.pem \
  -e PORTITOR_ISSUER_CREDENTIAL_DEFINITIONS_FILE=/issuer-credentials.json \
  -e PORTITOR_MANAGEMENT_API_KEY_FILE=/run/secrets/issuer-management-key \
  -e PORTITOR_MANAGEMENT_BIND=0.0.0.0:8071 \
  ghcr.io/brunopacheco1/portitor-issuer@sha256:<digest>
```

The public port (8070) serves the DID document, the issuer metadata,
credential requests and their status, the status lists and the bundles,
to participants' identities, verifiers and connectors
([api/issuer-openapi.json](api/issuer-openapi.json)). The
[rules for all three components](#rules-for-all-three-components) apply.

Check after start: `curl -sf https://issuer.example.com/.well-known/did.json`
and `curl -sf https://issuer.example.com/issuer/metadata`. The readiness
check (`GET /api/check/readiness` on the management port) answers HTTP
200; it checks `database`, `key` and `status-lists`.

### Registering participants and issuing

1. Register each participant (its DID and claims) through the management
   API. A DID that is not registered gets `401` from the issuer service.
2. Give participants the issuer's DID; each adds it to
   `PORTITOR_TRUSTED_ISSUERS` (identity and connector) and asks for its
   credentials (or you send it an offer).
3. When what you say about a participant changes, replace its claims
   (`PUT`, below) and let it ask again; revoke what no longer holds.
4. When a participant leaves, revoke its credentials. Revocation cannot
   be undone.

Management API (`Authorization: Bearer <key>`; described in
[api/issuer-management-openapi.json](api/issuer-management-openapi.json)):

| Call | Does |
|---|---|
| `POST /v1/participants` `{"did": ..., "claims": {...}}` | registers a participant (409 if registered) |
| `GET /v1/participants` | lists them |
| `PUT /v1/participants/{did}` `{"claims": {...}}` | since 1.4: replaces all of a participant's claims (404 if not registered); it stays registered. Issued credentials keep their claims; a request decided from now on gets the new ones |
| `DELETE /v1/participants/{did}` | removes a registration (the DID percent-encoded as a whole, for example `jq -rR @uri`); issued credentials stay valid until revoked |
| `POST /v1/offers` `{"participantDid": ..., "credentialIds": [...]}` | sends a `CredentialOfferMessage` to the participant's credential service |
| `GET /v1/credentials?holder={did}` | lists issued credentials, with their delivery state (`PENDING`, `DELIVERED`, `FAILED`) |
| `POST /v1/credentials/{id}/revoke` | revokes one: its bit is set and the status list signed again. Revoking again signs the list again, so after a `500` simply repeat the call |

Who gets what (ADR 0018):

- Only registered participants may call the issuer service: anyone else
  gets `401`, before the issuer resolves its DID, and nothing is kept.
  A participant whose registration is deleted gets `401` from then on;
  a request it made before that is still waiting ends `REJECTED`.
- A request for an id not in the metadata, beyond
  `PORTITOR_ISSUER_MAX_ACTIVE_PER_HOLDER`, or when the profile's status
  list is full, ends `REJECTED`; nothing is sent to the holder, which
  reads the status.
- Each credential gets a random free position in its status list (W3C
  Bitstring Status List: "SHOULD assign indexes randomly").
- A delivery that fails for a passing reason (no answer, the holder's
  DID or credential service not found, HTTP 401, 408, 429 or 5xx) is
  retried, waiting 1, 2, 4 ... seconds up to an hour, for about 8 hours.
  Any other 4xx answer (400, 403, 404, ...) means the holder refuses the
  message: it is not retried. Either way it is then `FAILED` in the list
  and logged (`delivery given up`, or `delivery refused by the holder,
  given up`); the credentials stay issued. Send the participant an offer
  so that it asks again.
- A request whose decision failed (for example the disk was full) stays
  `RECEIVED` and is decided again within a minute.

### Schema and vocabulary bundle (optional)

The authority can publish a signed bundle of SHACL shapes and code lists
that connectors check datasets and DSP messages against (ADR 0005). A
bundle may also hold JSON-LD contexts (role `context`); connectors use them
only to read DSP messages whose `@context` names their URL, never in the
catalog.

1. Make a **bundle key**, apart from the issuer key:
   `openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out bundle-key.pem`.
   Keep it offline, like the issuer key backup. Or, since 1.6, keep it
   in OpenBao as its own transit key
   ([The bundle key in OpenBao](#the-bundle-key-in-openbao)).
2. Put the files in a folder with a `bundle.json` that lists each file
   and its role (`datasets` with the `dct:accessRights` values it applies
   to, `messages`, `vocabulary`, `context` with its URL). The format is
   documented in `crates/portitor-issuer/src/bundle_build.rs`;
   [examples/bundle/healthdcat-ap-r9](../examples/bundle/healthdcat-ap-r9)
   is a full example. Its `shapes/ehds-minimum` files are our own, not
   HealthDCAT-AP's: they require the EHDS minimum metadata
   ([ADR 0040](adr/0040-ehds-dataset-descriptions.md)). Copy them, change
   them or leave them out. Code lists go in as N-Triples:
   `scripts/reduce_code_lists.py` keeps only the triples the shapes need.
3. Build and sign it, offline:
   ```sh
   portitor-issuer bundle build --in ./bundle-src --out ./bundles --version 2026-11 \
     --profile https://data.health.europa.eu/healthdcat-ap/releases/release-9/ \
     --authority did:web:issuer.example.com --kid 'did:web:issuer.example.com#bundle-key' \
     --key bundle-key.pem [--issued 2026-11-14T09:00:00Z]
   ```
   With the key in OpenBao, give `--openbao-key portitor-bundle` in place
   of `--key`, and the `PORTITOR_OPENBAO_*` settings in the environment;
   a name equal to `PORTITOR_OPENBAO_KEY`, if set, is refused.
   It refuses RDF/XML, paths that leave the folder, files over 64 MiB, and
   a version folder that exists already: a published version never
   changes. It also refuses a role it does not know (only `datasets`,
   `messages`, `vocabulary` and `context` in this version), so a
   misspelt role is never published. It checks its own result as a connector will, and prints the
   public key as a JWK. `--issued` is a UTC date and time
   (`YYYY-MM-DDThh:mm:ssZ`); without it, the time of the build is used. It also points `latest.json` at the new version,
   unless that file names a version issued later, or you pass
   `--not-latest` (to publish a version that connectors do not take
   yet). **Keep the output folder offline**, with the public key beside it,
   and give the issuer a copy of it: you need the offline one to change the
   bundle key, above all after a leak.
4. Copy the output folder to the issuer's machine (for a later version: its
   folder first, then `latest.json`). Put the public JWK in `PORTITOR_ISSUER_BUNDLE_KEY_FILE` (or the
   transit key's name in `PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY`) and the
   copied folder in `PORTITOR_ISSUER_BUNDLE_DIR`, and restart the issuer. Check:
   `curl -sf https://issuer.example.com/bundles/latest.json`.
5. Tell participants the URL (`https://issuer.example.com/bundles/`) and
   your DID. A new version is a new folder; connectors that follow
   `latest` take it at their next check (within an hour by default),
   without a restart. They never go back to an older version, so to undo
   a version, publish a newer one.

The issuer serves only `manifest.json`, `manifest.jws` and the files the
version's manifest lists; anything else is 404. Since 1.8 a file that is
there but cannot be read, or a missing bundle folder, is 500, not 404: after a change of the bundle
key a 404 means that you gave the version up.

To change the bundle key, see
[Changing the bundle key](OPERATING.md#changing-the-bundle-key).

Roles and older connectors (ADR 0005): a connector skips a
file whose role it does not know, with a warning, and uses the rest of
the bundle. So a later version of the issuer can add a new kind of file
without breaking the members that have not upgraded. **The limit: a
connector that skips a new kind of rule does not enforce it.** If every
member must enforce a new rule, wait until all have upgraded before you
rely on it. Keep at least one file with a role every member knows: a
connector refuses a bundle in which it knows no role. The issuer itself
is strict: it builds, signs and serves only roles it knows, so publish
a new role with the issuer version that has it.

### Signed pointer to the newest version (optional)

Since 1.8 ([ADR 0043](adr/0043-bundle-expiry-and-key-rotation.md)).
`latest.json` is not signed, so someone between you and the members could
hold a new version back unnoticed. The signed pointer, `latest.jws`, names
the newest version and **expires**: when you do not renew it in time, each
connector keeps its bundle and reports it as stale.

Decide first who renews it, as every member sees it when nobody does:

- **A scheduled job, every day, for 7 days** (recommended). The pointer
  key is then online. Whoever steals it can hold a new version back, but
  cannot make a bundle.
- **A person, for 30 to 90 days,** with a key that stays offline, as the
  bundle key does. Choose this when a member uses EDC 1.0.0-RC8 or older:
  these accept a credential signed with any key of your DID document.

1. Make a **pointer key**, apart from the bundle key and the issuer key,
   with the `openssl` command of step 1 above, or as its own transit key in
   OpenBao ([The bundle key in OpenBao](#the-bundle-key-in-openbao): only
   the second policy, for its own name and the token that runs
   `bundle renew`; the issuer needs no right on it).
2. Sign the first pointer, in the folder the issuer serves. The version is the
   one `latest.json` names:
   ```sh
   portitor-issuer bundle renew --bundles /srv/bundles --valid-days 7 \
     --key bundle-pointer-key.pem
   ```
   (`--openbao-key` in place of `--key`, as for `bundle build`.) It writes
   `latest.jws` and prints the public key as a JWK. User `65532` must be
   able to read the file; later renewals keep its rights.
3. Put that JWK in `PORTITOR_ISSUER_BUNDLE_POINTER_KEY_FILE` and restart
   the issuer. From then on connectors require the pointer. The start
   log says whether they can use it.
4. Run `bundle renew` from a scheduled job, and **after you have copied a
   new version there**: until then connectors do not see it.

Let the job alert you when it fails, and keep the clock of its machine
right: a connector refuses a pointer signed more than a minute in the
future, and the command fails when the pointer that is there was signed
later than now.

To change the pointer key, run `bundle renew` with the new key in a copy of
the folder without `latest.jws`, then give the issuer that folder and the
new JWK in one restart (with several replicas, stop all, then start them).
Give the scheduled job the new key and the new folder at the same time, and
run it once: with the old ones it would go on without an error. To stop using the pointer, remove the setting and
restart: connectors follow `latest.json` again.

### An EDC Issuer Service as the issuer

A dataspace can use the Issuer Service of EDC IdentityHub in place of,
or next to, `portitor-issuer`. The EDC interop test does this
([TESTING](TESTING.md#a-second-issuer-the-edc-issuer-service); EDC
version in [ARCHITECTURE](ARCHITECTURE.md#specification-versions)).
What to know:

- **Trust.** Each participant lists the Issuer Service's DID in
  `PORTITOR_TRUSTED_ISSUERS`, on the identity and the connector. That
  trusts it for every credential type. Its DID document must name an
  `IssuerService` endpoint: Portitor's identity finds it there.
- **Key.** Give the Issuer Service a P-256 key (ES256), or an RSA key
  for PS256. An EDC participant context that makes its own key gets
  Ed25519, which Portitor does not verify.
- **Request status.** With the EDC version tested,
  `GET /v1/credential-requests/{holderPid}` on Portitor's identity shows
  `issuerStatusError`: EDC answers the request with a `Location` that
  leaves out the path of its issuance API. This is expected. The
  credential arrives all the same.
- **Validity.** Issue credentials that are valid for much longer than
  seven days if EDC participants hold them: an EDC IdentityHub asks for
  a new credential every minute once the one it holds has less than
  seven days left.

## Step 2: identity (every participant)

**Mandatory for every participant.** The identity component holds the
participant's key and credentials and answers for it in the
Decentralized Claims Protocol v1.0.1 (ADR 0015): its DID document, a
Secure Token Service (STS) for the own connector, and the credential
service that other participants query. One process per participant.
Deploy it before the connector: the connector checks it at start.

### Before you deploy the identity

- [ ] **DID.** A `did:web` DID whose document this component serves, for
  example `did:web:identity.example.com`. did:web maps it to
  `https://identity.example.com/.well-known/did.json` (or
  `/<path>/did.json` for a DID with a path), so your proxy must route that
  path to the component. The connector's `PORTITOR_PARTICIPANT_ID` is the
  same DID.
- [ ] **Key.** One P-256 private key, unencrypted PKCS#8 PEM, never
  leaving this component:
  `openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out identity-key.pem`.
  Mount it read-only. A SEC1 key (`BEGIN EC PRIVATE KEY`) is refused; convert it
  with `openssl pkcs8 -topk8 -nocrypt`. The key id in the DID document is
  the key's JWK thumbprint (RFC 7638), shown in the start log.
  Or keep the key in OpenBao instead
  ([Key in OpenBao](#key-in-openbao-optional)).
- [ ] **STS client secret.** `openssl rand -hex 32`, mounted as a file into
  both the identity component and the connector
  (`PORTITOR_STS_CLIENT_SECRET_FILE` in both).
- [ ] **Trusted issuers.** The DIDs whose credentials you accept
  (`PORTITOR_TRUSTED_ISSUERS`). Only these may deliver credentials
  (Storage API) or offers.
- [ ] **Management API key.** `openssl rand -hex 32`, kept in your
  secret store and mounted as a file. You need it to ask issuers for
  credentials and to manage credentials.
- [ ] **Database.** A PostgreSQL database and user for the identity
  ([Database](#database)): credentials, requests, offers, Gaia-X runs.
- [ ] **Gaia-X** (optional): a certificate for the identity
  key, the notary's registration number credential and a participant
  file ([Gaia-X onboarding](#gaia-x-onboarding-optional)).
- [ ] **Network.** Inbound from other participants, through your proxy:
  the DID document and the credential service. Inbound from your own
  connector only: the STS (`/sts/token`; on its own port with
  `PORTITOR_STS_BIND`, recommended). Outbound: other participants'
  and trusted issuers' DID documents (`https://`), the issuers'
  `IssuerService` (metadata, credential requests, request status), and
  its database.

### Identity settings

Besides the [settings of every component](#settings-of-every-component):

| Variable | Default | Meaning |
|---|---|---|
| `PORTITOR_IDENTITY_KEY_FILE` | none (**required**, unless the key is in OpenBao) | The PEM key; never with `PORTITOR_OPENBAO_URL` ([Key in OpenBao](#key-in-openbao-optional)) |
| `PORTITOR_CREDENTIAL_SERVICE_URL` | none (**required**) | Public `https://` base URL of the credential service, for example `https://identity.example.com/cs` |
| `PORTITOR_STS_CLIENT_SECRET_FILE` | none (**required**) | The STS secret, at least 32 characters; the connector mounts the same file |
| `PORTITOR_STS_CLIENT_ID` | `PORTITOR_PARTICIPANT_ID` | The client id your connector sends |
| `PORTITOR_STS_BIND` | none (the STS is on the public port) | Since 1.6. Address of a port for the STS alone, for example `0.0.0.0:8092`; `/sts/token` then leaves the public port. Keep this port on the internal network ([R-42](RISKS_AND_TECHNICAL_DEBTS.md#r-42)) |
| `PORTITOR_TRUSTED_ISSUERS` | none (**required**) | Comma-separated issuer DIDs |
| `PORTITOR_TRUSTED_ISSUER_TYPES` | none (every trusted issuer for every type) | Since 1.4. Comma-separated `<issuer DID>=<credential type>` items, as on the connector ([Trusted issuers by type](#trusted-issuers-by-type)) |
| `PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS` | `60` | Since 1.4. Seconds between two reads of the held credentials' status lists, `0` (never) to `86400`; a revoked, suspended or uncheckable credential is no longer presented ([Revoked credentials](#getting-a-credential)) |
| `PORTITOR_SCOPE_TYPE_ALIASES` | `org.eclipse.edc.vc.type` | Comma-separated scope aliases that mean "credentials of this type", besides DCP's `org.eclipse.dspace.dcp.vc.type` |
| `PORTITOR_IDENTITY_RETIRED_KEY_FILES` | none | Only during a key change: the old **public** keys, comma-separated paths ([Rotating a key](OPERATING.md#rotating-a-key)) |
| `PORTITOR_IDENTITY_CERTIFICATE_CHAIN_FILE` | none | Gaia-X only: the PEM chain of the identity key, the key's certificate first |
| `PORTITOR_GAIAX_COMPLIANCE_URL` | none (Gaia-X off) | Base URL of a Gaia-X compliance service, for example `https://compliance.lab.gaia-x.eu/v2` |
| `PORTITOR_GAIAX_COMPLIANCE_DID` | none | Gaia-X only: the `did:web` DID of that service, for example `did:web:compliance.lab.gaia-x.eu:v2` |
| `PORTITOR_GAIAX_PARTICIPANT_FILE` | none | Gaia-X only: the participant file |

- The credential service URL is written into the DID document; its path
  is where the component serves it (the example serves
  `/cs/presentations/query`, `/cs/credentials`, `/cs/offers`).
- Only trusted issuers may deliver credentials (Storage API) or offers,
  and nothing is sent to any other issuer. An issuer limited by
  `PORTITOR_TRUSTED_ISSUER_TYPES` may deliver and offer only its types;
  a delivery or offer with another type gets `400` with the reason, and
  the identity does not ask it for another type.
- To switch EDC's scope alias off, set `PORTITOR_SCOPE_TYPE_ALIASES` to
  `org.eclipse.dspace.dcp.vc.type`.
- The Gaia-X settings go together
  ([Gaia-X onboarding](#gaia-x-onboarding-optional)):
  `PORTITOR_GAIAX_COMPLIANCE_URL` needs the chain, the participant file
  and `PORTITOR_GAIAX_COMPLIANCE_DID`.

### Key in OpenBao (optional)

Since 1.6 the key may stay in the transit secrets engine of
[OpenBao](https://openbao.org/) instead of a PEM file
([ADR 0033](adr/0033-key-custody-with-openbao.md)): OpenBao signs, the
private key never leaves it, and a key change needs no file and no
restart ([Rotating a key in OpenBao](OPERATING.md#rotating-a-key-in-openbao)).
The PEM file stays the default. The settings below have the same names
for the identity and the issuer.

| Variable | Default | Meaning |
|---|---|---|
| `PORTITOR_OPENBAO_URL` | none (key in a file) | Base URL of OpenBao, `https://` (plain `http://` only with `PORTITOR_ALLOW_HTTP`, tests only). With it set, `PORTITOR_IDENTITY_KEY_FILE` (identity) or `PORTITOR_ISSUER_KEY_FILE` (issuer) must not be set: the start refuses both |
| `PORTITOR_OPENBAO_TOKEN_FILE` | none (**required** with the URL) | The file OpenBao Agent writes the token to; read for every call, so a renewed token is used at once |
| `PORTITOR_OPENBAO_CA_FILE` | none (the system's CAs) | PEM file of the CAs of OpenBao's TLS certificate; only these are trusted |
| `PORTITOR_OPENBAO_TRANSIT_MOUNT` | `transit` | Where the transit engine is mounted |
| `PORTITOR_OPENBAO_KEY` | none (**required** with the URL) | The transit key's name |
| `PORTITOR_OPENBAO_SIGNING_DELAY_SECONDS` | `300` | `0` to `86400`. A new key version is listed in the DID document at once and signs only once it is this old; set it to at least the longest DID document cache of your data space's verifiers |

- Another `PORTITOR_OPENBAO_*` setting without the URL is refused.
- Each call to OpenBao waits at most 2 seconds. When OpenBao does not
  answer, is sealed or refuses the token, the routes that sign answer
  `503`, the DID document too, and the readiness check `key` fails with
  the reason. At start, an OpenBao that does not answer is logged and
  the component starts; a key that is missing or not `ecdsa-p256` stops
  the start.
- `PORTITOR_IDENTITY_RETIRED_KEY_FILES` (identity) and
  `PORTITOR_ISSUER_RETIRED_KEY_FILES` (issuer) still work: the public
  keys of PEM files used before the move to OpenBao.
- Gaia-X: the certificate chain is for one key version. `x5u` is on
  that version, and a Gaia-X run is refused (and logged) while another
  version signs.

**Production setup.** OpenBao's dev mode (`bao server -dev`, in-memory,
unsealed, root token, plain HTTP) is only for CI and the scenarios;
never use it for a real key. In production:

1. **OpenBao over TLS**, initialised and unsealed as its documentation
   says. If its certificate comes from a private CA, mount that CA
   read-only and set `PORTITOR_OPENBAO_CA_FILE`.
2. **A non-exportable key.** Enable the engine once, and create one key
   per component, type `ecdsa-p256` (ES256), without `exportable` or
   `allow_plaintext_backup` (both default to `false` and cannot be
   switched off again):

   ```sh
   bao secrets enable transit
   bao write transit/keys/portitor-identity type=ecdsa-p256
   ```

3. **A least-privilege policy**: read the key (its public versions) and
   sign with it, nothing else: no rotate, no config, no export, no
   other key. Rotation is an operator's task, with an operator's
   token. `crates/portitor-runtime/tests/openbao.rs` checks in CI that
   this policy is enough to sign and refuses a rotation.

   ```sh
   bao policy write portitor-identity - <<'POLICY'
   path "transit/keys/portitor-identity" {
     capabilities = ["read"]
   }

   path "transit/sign/portitor-identity" {
     capabilities = ["update"]
   }
   POLICY
   ```

4. **The token from OpenBao Agent.** Run OpenBao Agent beside the
   identity (a sidecar in Kubernetes) with auto-auth and a file sink on
   a memory file system shared with the identity. The Agent logs in,
   renews the token, and writes it again before it expires; the identity
   reads the file for every call. With AppRole
   (`bao auth enable approle`, `bao write auth/approle/role/portitor-identity token_policies=portitor-identity token_ttl=1h token_max_ttl=24h`):

   ```hcl
   vault {
     address = "https://openbao.internal:8200"
     ca_cert = "/etc/openbao-agent/ca.pem"
   }

   auto_auth {
     method "approle" {
       config = {
         role_id_file_path   = "/etc/openbao-agent/role-id"
         secret_id_file_path = "/etc/openbao-agent/secret-id"
       }
     }

     sink "file" {
       config = {
         path = "/run/openbao/token"
         mode = 0640
       }
     }
   }
   ```

   In Kubernetes, use `method "kubernetes"` with
   `config = { role = "portitor-identity" }` instead, bound to the
   identity's service account. The identity mounts `/run/openbao`
   read-only and sets:

   ```sh
   -e PORTITOR_OPENBAO_URL=https://openbao.internal:8200 \
   -e PORTITOR_OPENBAO_CA_FILE=/etc/portitor/openbao-ca.pem \
   -e PORTITOR_OPENBAO_TOKEN_FILE=/run/openbao/token \
   -e PORTITOR_OPENBAO_KEY=portitor-identity \
   ```

   with no `PORTITOR_IDENTITY_KEY_FILE`.
5. **Check after start**: the readiness check `key` passes
   (`curl -sf http://127.0.0.1:8091/api/check/readiness`), and the DID
   document lists the key: `bao read transit/keys/portitor-identity`
   shows the same public key.

#### The bundle key in OpenBao

The authority's schema and vocabulary bundle key
([Schema and vocabulary bundle](#schema-and-vocabulary-bundle-optional))
may be in OpenBao too, as **its own transit key**, never the issuer's
credential key ([ADR 0033, "The bundle key"](adr/0033-key-custody-with-openbao.md#the-bundle-key)).
The issuer only reads its public key, for its DID document
(`<did>#bundle-key`); `portitor-issuer bundle build --openbao-key`
signs with it, wherever bundles are built.

```sh
bao write transit/keys/portitor-bundle type=ecdsa-p256
```

The issuer's policy (as in step 3, with the issuer's key name) gets
`read` on the bundle key, and nothing else on it:

```hcl
path "transit/keys/portitor-bundle" {
  capabilities = ["read"]
}
```

Whoever runs `bundle build` gets its own token, with this policy:
`read` (to find the key's one version and its public key) and `sign`
(`update` on the sign path):

```sh
bao policy write portitor-bundle-build - <<'POLICY'
path "transit/keys/portitor-bundle" {
  capabilities = ["read"]
}

path "transit/sign/portitor-bundle" {
  capabilities = ["update"]
}
POLICY
```

Set `PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY=portitor-bundle` on the issuer.
For `bundle build`, set `PORTITOR_OPENBAO_URL`,
`PORTITOR_OPENBAO_TOKEN_FILE` (that token), and, as for the issuer,
`PORTITOR_OPENBAO_CA_FILE` and `PORTITOR_OPENBAO_TRANSIT_MOUNT`;
`PORTITOR_OPENBAO_KEY` is not used.

- **One version only.** The DID document lists one bundle key, so the
  transit key must have one live version. Do not rotate it; since 1.8,
  make a new transit key and sign the bundles again
  ([Changing the bundle key](OPERATING.md#changing-the-bundle-key)). With more
  than one live version (`min_decryption_version` below
  `latest_version`), `bundle build` refuses to sign, the issuer stops at
  start, and a running issuer logs an error and leaves the bundle key
  out of its DID document (connectors then keep the bundle they use).
  The error names TD-16. To get back, keep one version: raise
  `min_decryption_version` to the latest; bundles signed by an older
  version then no longer verify, so build them again.
- The issuer reads the bundle key when it serves its DID document (a
  read is reused for at most 5 seconds, as for the credential key).
  When OpenBao does not answer, the DID document is `503`, as for the
  credential key; at start, it is logged and the issuer starts.

The OpenBao settings, the CA file and the token file are frozen
([STABILITY](STABILITY.md#settings-of-every-binary)). The OpenBao
version tested is pinned in `.github/workflows/ci.yml` (job `openbao`).

### Identity endpoints

| Port | Path | Who calls it |
|---|---|---|
| public | `GET /.well-known/did.json` (or the DID's path) | anyone |
| public, or the STS port with `PORTITOR_STS_BIND` | `POST /sts/token` | your connector only (client id and secret); route it on the internal network only, never through the public proxy. With `PORTITOR_STS_BIND` it is not on the public port at all |
| public | `POST <credential service>/presentations/query` | verifiers, with a self-issued ID token and an access token from your STS (DCP 5.4) |
| public | `POST <credential service>/credentials`, `/offers` | trusted issuers (DCP 6.5, 6.6) |
| public | `GET /health` | probes |
| public | `GET {base}/.well-known/x509CertificateChain.pem` | anyone, with a chain set (Gaia-X services read it through `x5u`). `{base}` is empty for a DID without a path, else the DID path (`/participants/a` for `did:web:host:participants:a`) |
| public | `GET {base}/credentials/gaiax/{legal-person,terms-and-conditions,registration-number}` | anyone, with Gaia-X on; `{base}` as above |
| management | `POST`, `GET /v1/credential-requests`, `GET /v1/credential-requests/{holderPid}`, `GET /v1/credentials`, `DELETE /v1/credentials/{id}`, `GET /v1/offers`, `POST /v1/offers/request`, `POST`, `GET /v1/gaiax/compliance`, `GET /v1/openapi.json` | operators ([OpenAPI](api/identity-management-openapi.json)) |
| management | `GET /api/check/liveness`, `/readiness`, `/startup`, `/health` | probes, no API key, also without the management API ([Health and logs](OPERATING.md#health-and-logs)). Readiness checks `database`, `key` and `did-document` |

The public endpoints are described in
[api/identity-openapi.json](api/identity-openapi.json).

### Run the identity

Docker (keys and secrets as read-only mounts):

```sh
docker run -d --name portitor-identity --restart unless-stopped \
  -p 8090:8090 \
  -p 127.0.0.1:8091:8091 \
  -v /srv/portitor/identity-db-password:/run/secrets/db-password:ro \
  -e PORTITOR_DATABASE_URL='postgresql://portitor_identity@db.internal:5432/portitor_identity?sslmode=verify-full' \
  -e PORTITOR_DATABASE_PASSWORD_FILE=/run/secrets/db-password \
  -v /srv/portitor/identity-key.pem:/run/secrets/identity-key.pem:ro \
  -v /srv/portitor/sts-client-secret:/run/secrets/sts-client-secret:ro \
  -v /srv/portitor/identity-management-key:/run/secrets/identity-management-key:ro \
  -e PORTITOR_PARTICIPANT_ID=did:web:identity.example.com \
  -e PORTITOR_IDENTITY_KEY_FILE=/run/secrets/identity-key.pem \
  -e PORTITOR_CREDENTIAL_SERVICE_URL=https://identity.example.com/cs \
  -e PORTITOR_STS_CLIENT_SECRET_FILE=/run/secrets/sts-client-secret \
  -e PORTITOR_TRUSTED_ISSUERS=did:web:issuer.example.com \
  -e PORTITOR_MANAGEMENT_API_KEY_FILE=/run/secrets/identity-management-key \
  -e PORTITOR_MANAGEMENT_BIND=0.0.0.0:8091 \
  ghcr.io/brunopacheco1/portitor-identity@sha256:<digest>
```

The [rules for all three components](#rules-for-all-three-components)
apply. Kubernetes: only port 8090 in the `Ingress`; probes on port 8091
([Health and logs](OPERATING.md#health-and-logs)). The connector mounts the same STS
secret file.

Check after start:

```sh
curl -sf https://identity.example.com/.well-known/did.json
```

### Getting a credential

The participant asks its issuer (for example the dataspace authority's
`portitor-issuer`) for credentials through the management API. The
issuer must be in `PORTITOR_TRUSTED_ISSUERS`, or nothing is sent.

1. Find the ids of the credentials you want in the issuer's metadata
   (DCP 6.7). The issuer's DID document names its `IssuerService` base
   URL; the metadata is at `<IssuerService>/metadata`:

   ```sh
   curl -s https://issuer.example.com/issuer/metadata
   ```

2. Ask for them:

   ```sh
   curl -X POST localhost:8091/v1/credential-requests \
     -H "Authorization: Bearer $(cat /srv/portitor/identity-management-key)" \
     -H 'Content-Type: application/json' \
     -d '{"issuerDid": "did:web:issuer.example.com", "credentialIds": ["membership-vc20"]}'
   ```

   The component resolves the issuer's DID, checks the ids against its
   metadata, records the request (`holderPid`) and sends a
   `CredentialRequestMessage` to `<IssuerService>/credentials` (DCP 6.4),
   with a self-issued ID token that carries an access token. The answer
   (`201`) gives the `holderPid` and the `statusUrl` where the issuer
   reports the request. If the issuer refuses it (an HTTP 4xx), or,
   since 1.5, its DID document or metadata cannot be read or used, the
   answer is `502` and nothing is kept: `detail` says what failed; fix
   the cause or wait, and ask again. A wrong request (an untrusted
   issuer, an id its metadata does not list) is answered `400`. If its answer is
   unknown (no answer in time, a network error, HTTP 408, 429 or 5xx),
   the issuer may have taken the request: the answer is `202` with the
   `holderPid` and a `sendError`, and the request stays `REQUESTED` so the
   issuer's delivery is still accepted. If no delivery comes, ask again
   with a new `holderPid`.

3. Follow it: `GET /v1/credential-requests/{holderPid}` shows the local
   state (`REQUESTED`, then `ISSUED` or `REJECTED`) and the issuer's
   status, read from the `statusUrl` (DCP 6.8), plus `sendError` while
   the issuer's answer to the request is unknown and `issuerPid` once it
   delivered. `GET /v1/credential-requests` lists all requests. An issuer
   such as `portitor-issuer` decides and delivers in the background, so
   the request stays `REQUESTED` for a moment: poll until it is `ISSUED`
   (`request_credentials` in `scripts/participants.sh` does).

The issuer then sends its `CredentialMessage` with that `holderPid` to
`<credential service>/credentials`. The component checks the issuer's
token, that the issuer is trusted and matches the request, that the token
carries back the access token sent with the request (it is valid 30
days, so a later delivery is refused and you ask again), and each
credential's signature, dates, type and subject (your DID). The issuer's
answer (`ISSUED` or `REJECTED`) closes the request. The same message
again (same `issuerPid` and status, for example when the issuer did not
get our reply) is answered `200` and stores nothing; any other delivery
for the same `holderPid` is refused, so a renewed credential needs a new
request. Credentials are stored as received (JWT); `GET
/v1/credentials` lists them and `DELETE /v1/credentials/{id}` removes one,
after which it is no longer presented.

**Revoked credentials.** From 1.4 the identity reads the status lists
of the credentials it holds every `PORTITOR_CREDENTIAL_STATUS_CHECK_SECONDS`
(default 60; `0` turns it off), as Eclipse EDC's IdentityHub does
(`edc.iam.credential.status.check.period`). A credential found revoked
or suspended is no longer presented (DCP v1.0.1, 5.4.2: a presentation
"SHOULD only include valid" credentials), and is presented again when
a suspension is lifted. A revocation is for good: from 1.5 a credential
recorded `REVOKED` is not checked again, and stays `REVOKED` if the
issuer clears its bit (W3C Bitstring Status List v1.0: revocation "is
not reversible"; EDC's IdentityHub does the same). Ask the issuer for a
new credential. You need not delete it: other participants
would refuse a presentation that holds it (DCP v1.0.1, 5.4.3, step 8),
and now it is left out. `GET /v1/credentials` shows the result
(`status`: `VALID`, `REVOKED`, `SUSPENDED` or `UNCHECKABLE`, and
`statusCheckedAt`; null until checked).

- A list is trusted as the connector trusts it: signed by the
  credential's issuer and valid now. The lists are fetched with the
  same HTTP client as other parties' DID documents.
- A credential whose lists cannot be read for a passing reason (no
  answer, or HTTP 408, 429 or 5xx, from the issuer's DID host or the
  list's server) keeps its last recorded status, and the log says so
  each round (`credential status cannot be read now`, WARN): an outage
  of a status list does not cut you off.
- A credential whose lists cannot be used for any other reason (HTTP
  404, a list signed by another party or not valid now, an issuer DID
  that cannot be resolved or that the block on internal addresses
  refuses, more than 4 status entries) is `UNCHECKABLE` and no longer
  presented: other participants' connectors refuse it, and the whole
  presentation with it. The log says so once, when it changes
  (`credential status cannot be checked`, WARN, with the `reason`). It
  is presented again once its lists can be read. A credential never
  checked is presented.
- From 1.5, a set bit in a list whose `statusPurpose` is neither
  `revocation` nor `suspension` (for example `refresh`) also makes the
  credential `UNCHECKABLE`, not `SUSPENDED` as in 1.4: other
  participants' connectors refuse a credential with any set bit. The
  same WARN line names the purpose in its `reason`. It is presented
  again once the bit is cleared.
- Each round reads every list once, also with a check every second.
- A revocation is seen within one period. Until then, verifiers may
  refuse you, as before 1.4. With the check off (`0`), delete a revoked
  credential by hand with `DELETE /v1/credentials/{id}`.
- With several replicas, one runs each round (a lease in the
  database, [ADR 0029](adr/0029-several-replicas.md)).

**Offers.** An issuer may tell you that credentials are waiting (DCP
6.6), for example before its key changes. `GET /v1/offers` lists the
offers; nothing is asked for by itself. To ask for what an issuer
offered: `POST /v1/offers/request` with `{"issuerDid": "..."}` (and
`credentialIds` to ask for only some).

**Issuers asked out of band.** For an issuer that is asked some other
way (for example the DCP TCK), leave `credentialIds` out: the request is
only recorded, so the Storage API accepts that issuer's delivery for the
`holderPid` you give, without an access token:

```sh
curl -X POST localhost:8091/v1/credential-requests \
  -H "Authorization: Bearer $(cat /srv/portitor/identity-management-key)" \
  -H 'Content-Type: application/json' \
  -d '{"issuerDid": "did:web:issuer.example.com", "holderPid": "membership-2026"}'
```

### Gaia-X onboarding (optional)

The identity can get a Gaia-X compliance credential for its participant
and keep it valid ([ADR 0021](adr/0021-gaia-x-onboarding.md)). It signs
a legal person credential (`gx:LegalPerson`) and a terms and conditions
credential (`gx:Issuer`) with its key, sends them with your registration
number credential to a Gaia-X compliance service, checks the answer
(`gx:ParticipantComplianceCredential`) and stores all four. Verifiers
then get them through the presentation API, for example with the scope
`org.eclipse.dspace.dcp.vc.type:ParticipantComplianceCredential` or
`org.eclipse.dspace.dcp.vc.type:LegalPerson` (a scope type `T` also
matches the Gaia-X type `gx:T`).

You need three things.

**1. A certificate for the identity key.** Gaia-X wants the key in the
DID document to come with an X.509 chain that ends at a Gaia-X trust
anchor. Keep the identity key; get a certificate for it:

- Make a certificate request (CSR) with the identity key, for the host
  of your DID:

  ```sh
  openssl req -new -key identity-key.pem -subj "/CN=identity.example.com" \
    -addext "subjectAltName=DNS:identity.example.com" -out identity.csr
  ```

- For tests (the Gaia-X Lab accepts certificates that are not EV, its
  compliance service README says): Let's Encrypt with your own key.
  `certbot certonly --csr` signs your CSR, so the key never leaves you:

  ```sh
  certbot certonly --webroot -w /var/www/html --csr identity.csr \
    --cert-path cert.pem --chain-path ca.pem --fullchain-path chain.pem
  ```

  `chain.pem` is the file to mount. certbot does not renew a `--csr`
  certificate by itself: run the same command again before it expires
  (Let's Encrypt certificates last 90 days).
- For production: a certificate from a Gaia-X trust anchor, that is an
  eIDAS trust service provider, or an EV SSL certificate where the Gaia-X
  Registry has no other option
  ([trust anchors](https://docs.gaia-x.eu/policy-rules-committee/compliance-document/25.10/Gaia-X_Trust_Anchors/)).
  Give the provider the same CSR.

Mount the chain (your certificate first, then the CA certificates) and
set `PORTITOR_IDENTITY_CERTIFICATE_CHAIN_FILE` to it. The identity refuses to
start if the first certificate is not for its key. It serves the chain at
`https://<your host>/.well-known/x509CertificateChain.pem` (below the DID
path, for a DID with one) and points to
it from the DID document (`x5u`). Route that path to the identity, like
the DID document. It reads the file again every minute: put the renewed
chain in place and nothing else is needed. A new file for another key is
refused and logged; the old chain stays.

**2. A registration number credential.** A notary of a Gaia-X Digital
Clearing House (GXDCH) checks your registration number (VAT ID, LEI code,
EORI, tax ID or a national company number) and signs a credential for
it. Ask once, for example at the Gaia-X Lab notary
(`https://registrationnumber.notary.lab.gaia-x.eu/v2`, API description
at `/v2/docs`):

```sh
base=https://identity.example.com/credentials/gaiax/registration-number
curl -s -G "https://registrationnumber.notary.lab.gaia-x.eu/v2/registration-numbers/vat-id/BE0762747721" \
  --data-urlencode "vcId=$base" --data-urlencode "subjectId=$base#cs" \
  > registration-number.jwt
```

Use `https://<your host>/credentials/gaiax/registration-number` (below the
DID path, for a DID with one) as
`vcId`, and the same with `#cs` as `subjectId`: the identity serves the
credential at that URL. The answer is a VC-JWT; keep it as a file.

**3. The participant file.** JSON, only Gaia-X terms, copied from the
Gaia-X ontology the compliance service expects:

```json
{
  "context": ["https://w3id.org/gaia-x/development#", {"schema": "https://schema.org/"}],
  "legalPerson": {
    "schema:name": "Example S.A.",
    "gx:legalAddress": {"type": "gx:Address", "gx:countryCode": "BE",
      "vcard:street-address": "1 Rue Example", "vcard:locality": "Bruxelles",
      "vcard:postal-code": "1000"},
    "gx:headquartersAddress": {"type": "gx:Address", "gx:countryCode": "BE",
      "vcard:street-address": "1 Rue Example", "vcard:locality": "Bruxelles",
      "vcard:postal-code": "1000"}
  },
  "termsAndConditions": "4bd7554097444c960292b4726c2efa1373485e8a5565d94d41195214c5e0ceb3",
  "registrationNumberCredential": "registration-number.jwt"
}
```

- `context`: the Gaia-X JSON-LD context, one IRI or a list. Add prefix
  definitions your claims use and the Gaia-X context lacks (here
  `schema:`).
- `legalPerson`: the claims of your legal person credential, without
  `id` and `gx:registrationNumber`: the identity writes both (the
  registration number points to the subject of the notary's
  credential).
- `termsAndConditions`: the `gaiaxTermsAndConditions` hash the compliance
  service expects (the value above is the one the 0.8 spike used).
- `registrationNumberCredential`: the file from step 2, absolute or next
  to the participant file.

The identity reads the file at start (and refuses to start if it is
wrong) and again at each run, so a changed file needs no restart.

**Run it.** Set `PORTITOR_GAIAX_COMPLIANCE_URL` and the service's DID,
`PORTITOR_GAIAX_COMPLIANCE_DID` (the identity refuses an answer signed by
any other DID). At start, if there is no
valid compliance credential, the identity runs at once; then it runs
again when two thirds of the credential's validity have passed (it is
valid at most 90 days). A failed run keeps the credentials you have and
is tried again after 1, 2, 4 ... seconds, at most one hour apart. To run
now, and to see the runs:

```sh
curl -X POST localhost:8091/v1/gaiax/compliance \
  -H "Authorization: Bearer $(cat /srv/portitor/identity-management-key)"
curl -s localhost:8091/v1/gaiax/compliance \
  -H "Authorization: Bearer $(cat /srv/portitor/identity-management-key)"
```

Each run shows `started`, `finished`, `outcome` (`RUNNING`, `SUCCEEDED`
or `FAILED`) and `error`. The legal person, terms and conditions and
registration number credentials of the last good run are public at
`https://<your host>/credentials/gaiax/{legal-person,terms-and-conditions,registration-number}`,
so anyone can check the digests in the compliance credential.

Network: outbound to the compliance service (`https://`); it calls back
your DID document, the certificate chain and the notary's DID. After
a key change, run again ([Rotating a key](OPERATING.md#rotating-a-key)): the chain
is published for the current key only.

## Step 3: connector (every participant)

**Mandatory for every participant.** The connector serves the catalog,
negotiates contracts and transfers data (DSP 2025-1). It does not run
alone: every DSP request is authenticated with DCP, in both directions
(ADR 0016), so it needs its participant's identity component
([step 2](#step-2-identity-every-participant)) with a
`MembershipCredential` from your dataspace's issuer in it. The connector
checks at start that its `PORTITOR_PARTICIPANT_ID` is the identity's DID
and that the STS signs for it, and refuses to start otherwise.

### Before you deploy the connector

Check each item and keep the answers in your own runbook.

- [ ] **Participant id.** The identity's DID (`PORTITOR_PARTICIPANT_ID`).
- [ ] **Public URL.** The `https://` URL partners use to reach you
  (`PORTITOR_PUBLIC_URL`).
- [ ] **STS secret.** The file you made for the identity, mounted into
  the connector too.
- [ ] **Datasets file.** A JSON file with the datasets you offer
  ([Datasets file](#datasets-file)), or a URL of your organisation with
  its list of allowed sources ([Datasets URL](#datasets-url)). A dataset that breaks a rule is
  rejected and left out of the catalog; the connector still starts.
  Test the file before a rollout and read the harvest job
  (`GET /v1/harvest-jobs`) after it.
- [ ] **Data sources.** For each dataset you transfer, the URL the
  connector fetches its data from (`portitor:source` in the datasets
  file). Partners never see it. It must be reachable from the connector,
  should be internal, and must not need credentials (none are sent).
  Plain `http://` is accepted here, since you set it; prefer `https://`.
  The harvest logs a warning for each dataset it adds or changes
  without a source.
- [ ] **Schema and vocabulary bundle** (optional). If your dataspace
  checks dataset metadata, its authority gives you the bundle's URL, the
  version to pin (if any) and its DID
  ([Schema and vocabulary bundle](#schema-and-vocabulary-bundle), ADR 0005).
- [ ] **Management API key.** Create a key (`openssl rand -hex 32`),
  keep it in your secret store, and mount it as a file
  (`PORTITOR_MANAGEMENT_API_KEY_FILE`). You need it to read the harvest
  jobs and, as consumer, to read catalogs, negotiate and transfer.
  Decide who may reach the management port; never expose it to the
  Internet.
- [ ] **Database.** A PostgreSQL database and user for the connector
  ([Database](#database)): negotiations, transfers, the dataset copy,
  the harvest jobs. With a bundle, `/data` holds the bundle cache, one
  per container.
- [ ] **Network.** Inbound: partners reach the DSP endpoints, including
  the consumer callbacks under `/dsp/2025-1/callback`, and the data
  plane (`/data`), through your proxy. Inbound from your probes and
  monitoring only: the management port. Outbound: its STS; its own
  identity's public URL (it reads its own DID document as partners do,
  at start and for the readiness check); partners'
  DID documents and credential services; the issuers' status list URLs;
  the callback addresses partners give it and, as consumer, the
  providers' DSP endpoints; your data sources; with a datasets URL, its
  host; its database; with a
  bundle, the authority's host; with telemetry on, your OTLP receiver.
  Allow only what it needs ([Security](#security)).

### Connector settings

Besides the [settings of every component](#settings-of-every-component):

| Variable | Default | Meaning |
|---|---|---|
| `PORTITOR_PUBLIC_URL` | none (**required**) | Your public base URL, for example `https://connector.example.com` |
| `PORTITOR_STS_URL` | none (**required**) | Your identity's STS token endpoint, for example `http://identity:8090/sts/token` |
| `PORTITOR_STS_ALLOW_HTTP` | `false` | `true` allows a plain `http://` `PORTITOR_STS_URL`, and nothing else |
| `PORTITOR_STS_CLIENT_SECRET_FILE` | none (**required**) | The STS secret, the same file as the identity's |
| `PORTITOR_STS_CLIENT_ID` | `PORTITOR_PARTICIPANT_ID` | Client id at the STS |
| `PORTITOR_TRUSTED_ISSUERS` | none (**required**) | Comma-separated DIDs trusted to issue credentials, usually the dataspace's `portitor-issuer` |
| `PORTITOR_TRUSTED_ISSUER_TYPES` | none (every trusted issuer for every type) | Since 1.4. Comma-separated `<issuer DID>=<credential type>` items that limit an issuer to those types ([Trusted issuers by type](#trusted-issuers-by-type)) |
| `PORTITOR_DCP_SCOPES` | `org.eclipse.dspace.dcp.vc.type:MembershipCredential` | Comma-separated scopes asked from callers' credential services, and granted to the counter-party in our tokens |
| `PORTITOR_POLICY_CREDENTIALS` | none (`MembershipCredential` only) | Credential types that offers may constrain ([Credential constraints](#credential-constraints)) |
| `PORTITOR_GAIAX_COMPLIANCE_ISSUERS` | none (no Gaia-X compliance credential accepted) | `did:web` DIDs of the Gaia-X compliance services you trust ([Gaia-X compliance](#gaia-x-compliance)) |
| `PORTITOR_STATUS_LIST_CACHE_SECONDS` | `300` | How long a verified status list is reused, `0` to `3600` ([Status list cache](#status-list-cache)) |
| `PORTITOR_DATASETS_FILE` | none (empty catalog) | The [datasets file](#datasets-file) |
| `PORTITOR_DATASETS_URL` | none | Since 1.8. A URL of your organisation to read the datasets from, instead of the file ([Datasets URL](#datasets-url)) |
| `PORTITOR_DATASETS_URL_TOKEN_FILE` | none (no token) | Since 1.8. The file with the bearer token for that URL |
| `PORTITOR_DATASETS_ALLOWED_SOURCES` | none (any source); **required** with `PORTITOR_DATASETS_URL` | Since 1.8. Comma-separated hosts and `s3://` buckets that a dataset's `portitor:source` may name ([Allowed sources](#allowed-sources)) |
| `PORTITOR_HARVEST_INTERVAL_SECONDS` | `3600` | Seconds between two harvest runs, `0` (only at start) to `31536000` (one year) |
| `PORTITOR_DATA_TOKEN_SECONDS` | `3600` | How long a data access token is valid after the transfer starts, `1` to `31536000` |
| `PORTITOR_BUNDLE_URL` | none (no SHACL checks) | `https://` URL of the authority's bundles folder, for example `https://issuer.example.com/bundles/` |
| `PORTITOR_BUNDLE_AUTHORITY` | none (**required** with a bundle) | The authority's `did:web` DID |
| `PORTITOR_BUNDLE_VERSION` | `latest` | `latest` follows the newest version; or one fixed version |
| `PORTITOR_BUNDLE_REFRESH_SECONDS` | `3600` | Seconds between two looks at `latest.json` or `latest.jws`, `0` (only at start) to `31536000`; not used with a fixed version |
| `PORTITOR_BUNDLE_CACHE_DIR` | `bundle-cache` next to `PORTITOR_DB_FILE` (`/data/bundle-cache` in the image) | Where the verified bundle and the version in use are kept |
| `PORTITOR_BUNDLE_DIR` | none | A local bundles folder instead of the URL, not together with `PORTITOR_BUNDLE_URL`; development and tests only |
| `AWS_ENDPOINT_URL_S3` | AWS S3 of `AWS_REGION` | Since 1.1. Base URL of your S3-compatible object storage, for example `http://rustfs:9000` ([Object storage and push](#object-storage-and-push-transfers)) |
| `AWS_REGION` | `us-east-1` | Since 1.1. Region in the request signature |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | none (no object storage) | Since 1.1. The object storage keys; both or neither. Checked only with `PORTITOR_PUSH_BUCKET` set |
| `AWS_SESSION_TOKEN` | none | Since 1.1. The session token of temporary keys (AWS STS), sent and signed as `x-amz-security-token` |
| `PORTITOR_PUSH_BUCKET` | none (push transfers as consumer refused) | Since 1.1. Bucket where data pushed to you lands; needs the keys |

- `PORTITOR_PUBLIC_URL` has no query or fragment. The DSP endpoint is
  this plus `/dsp/2025-1`, the consumer callback address this plus
  `/dsp/2025-1/callback`.
- `PORTITOR_STS_URL` is `<identity base URL>/sts/token`, on the internal
  network. The connector refuses to start with an `http://` STS URL
  unless `PORTITOR_STS_ALLOW_HTTP` or `PORTITOR_ALLOW_HTTP` is `true`.
- Trusted issuers issue the `MembershipCredential` and the credentials
  of credential constraints.
- Each entry of `PORTITOR_DCP_SCOPES` must be a DCP scope
  (`org.eclipse.dspace.dcp.vc.type:<Type>[:access]` or
  `org.eclipse.dspace.dcp.vc.id:<id>`). The type `VerifiableCredential`
  is refused, as it would let a partner read every credential.
- A bundle setting without `PORTITOR_BUNDLE_URL` or
  `PORTITOR_BUNDLE_DIR` stops the start.
- Leave the three time settings and the cache folder at their defaults,
  unless consumers need longer than an hour to fetch.

### Run the connector

Docker (the [rules for all three components](#rules-for-all-three-components)
apply; the management port is published on the host's loopback only):

```sh
docker run -d --name portitor-connector --restart unless-stopped \
  -p 8080:8080 \
  -p 127.0.0.1:8081:8081 \
  -v /srv/portitor/datasets.json:/datasets.json:ro \
  -v portitor-data:/data \
  -v /srv/portitor/connector-db-password:/run/secrets/db-password:ro \
  -e PORTITOR_DATABASE_URL='postgresql://portitor_connector@db.internal:5432/portitor_connector?sslmode=verify-full' \
  -e PORTITOR_DATABASE_PASSWORD_FILE=/run/secrets/db-password \
  -e PORTITOR_PARTICIPANT_ID=did:web:identity.example.com \
  -e PORTITOR_PUBLIC_URL=https://connector.example.com \
  -e PORTITOR_DATASETS_FILE=/datasets.json \
  -v /srv/portitor/sts-client-secret:/run/secrets/sts-client-secret:ro \
  -e PORTITOR_STS_URL=http://identity:8090/sts/token -e PORTITOR_STS_ALLOW_HTTP=true \
  -e PORTITOR_STS_CLIENT_SECRET_FILE=/run/secrets/sts-client-secret \
  -e PORTITOR_TRUSTED_ISSUERS=did:web:issuer.example.com \
  -v /srv/portitor/management-key:/run/secrets/portitor-key:ro \
  -e PORTITOR_MANAGEMENT_API_KEY_FILE=/run/secrets/portitor-key \
  -e PORTITOR_MANAGEMENT_BIND=0.0.0.0:8081 \
  ghcr.io/brunopacheco1/portitor-connector@sha256:<digest>
```

The STS lines point at the identity component of
[step 2](#step-2-identity-every-participant), reached on an internal
network as `identity`; without them the connector does not start. The
`/data` volume holds only the bundle cache.

The management lines: without `PORTITOR_MANAGEMENT_BIND` the port
cannot be reached from outside the container, and without the key it
serves only the health checks.

Check after start, the last two on the host:

```sh
curl -sf https://connector.example.com/health          # "ok"
curl -s  https://connector.example.com/.well-known/dspace-version
curl -sf localhost:8081/api/check/readiness
curl -s  localhost:8081/v1/harvest-jobs \
  -H "authorization: Bearer $(cat /srv/portitor/management-key)"
```

The log line `portitor-connector listening` shows the bind address, the number
of datasets in the catalog after the start harvest, and the database file.
`catalog ready` comes just before it. `management API off` means no key
file is set (or the variable is empty): the management port then serves
only the health checks. A missing, unreadable or too short key file
stops the start with an error.

### What the connector does

The DSP endpoints follow the HTTPS bindings of
[DSP 2025-1](https://eclipse-dataspace-protocol-base.github.io/DataspaceProtocol/2025-1-err2/).
Every route is described in [api/openapi.json](api/openapi.json) (public
port) and [api/management-openapi.json](api/management-openapi.json)
(management port).

- **As provider**, the connector agrees to a request for an offer in
  its catalog, then finalizes once the consumer verifies. It sends its
  messages to the consumer's `callbackAddress`.
- **As consumer**, it accepts the provider's offer and verifies its
  agreement. Providers send their messages to its callback endpoints
  (`/dsp/2025-1/callback/...`). Your own systems start negotiations and
  transfers through the [management API](#management-api).
- **Messages are not lost.** Each outgoing message is saved before it is
  sent, and sent again after a restart
  ([ADR 0007](adr/0007-outbox-and-proof-of-delivery.md)). A send is
  tried up to 4 times when no answer came, or the answer was 408, 429
  or 5xx; any other answer ends the tries. If a send fails, the
  connector asks the partner for its state before giving up. If the
  message did not arrive, it terminates the negotiation or transfer. A
  partner's message that arrives before its acknowledgement of ours is
  recorded proves ours arrived, so it is accepted at once.
- **Pull transfers** (`HttpData-PULL`,
  [ADR 0013](adr/0013-transfer-and-data-plane.md)). The connector
  accepts a transfer request under a finalized agreement held by the
  caller, starts it at once and sends the consumer a data address:
  `{PORTITOR_PUBLIC_URL}/data/{flowId}` with a bearer token. The token
  works while the transfer is started and for
  `PORTITOR_DATA_TOKEN_SECONDS` after the start. The connector then
  fetches the dataset's `portitor:source` and streams its answer (2xx
  only, with its `Content-Type`). A request for a dataset without a
  source is refused. A transfer request sent again by the same consumer
  with the same `consumerPid` starts nothing new: the answer is the
  transfer it already has.
- **Push transfers** (`HttpData-PUSH`, since 1.1,
  [ADR 0027](adr/0027-push-transfers-and-object-storage.md)). The
  connector sends the data itself, as provider, or receives it into its
  object storage, as consumer. See
  [Object storage and push transfers](#object-storage-and-push-transfers).

### Datasets file

The datasets file has one of two forms, with the same datasets in both:

- a **JSON array** of DSP 2025-1 `Dataset` objects, as the catalog serves
  them, without `@context`
  ([examples/datasets.json](../examples/datasets.json));
- since 1.8, a **DSP `Catalog`** in JSON-LD, with the datasets in
  `dataset`
  ([examples/datasets-catalog.json](../examples/datasets-catalog.json),
  [ADR 0041](adr/0041-harvest-json-ld-from-a-file-or-url.md)).

A `Catalog` document is refused, and the run fails, when one of these
rules is broken:

- Its `@context` is the DSP 2025-1 context URL alone,
  `https://w3id.org/dspace/2025/1/context.jsonld` (the text, or a list
  with only that text). Portitor does not convert from another context.
  A dataset may leave `@context` out, or repeat the same one as a
  list.
- Its `@type` is the text `Catalog`, and it has the `@id` and the
  `participantId` that DSP requires. The last two are not compared with
  your connector's own and are not shown to anyone.
- `dataset` is a list with at least one dataset, and at least one of them
  has an `@id` that can be read. To offer no datasets,
  use a file with an empty JSON array, `[]`.
- It has no nested `catalog`, no `@graph`, and no offer
  (`hasPolicy`), `portitor:source` or `portitor:accessPolicy` of its own:
  those belong on each dataset. Any other key that starts with `@` or
  `portitor:` is refused too, and so is `dcat:dataset`. Other properties
  of the catalog, such as `dct:title` or `service`, are not used.

For the datasets, in both forms:

- Each dataset needs at least one offer (`hasPolicy`) and one
  distribution with a `format`. Leave `accessService` out: the connector
  sets it to its own data service.
- Other properties, such as `dct:title` or `dcat:keyword`, are kept and
  served as written (the DSP context defines the `dct`, `dcat` and
  `odrl` prefixes).
- Give each dataset you want to transfer its data with
  `portitor:source`, an HTTP(S) URL that the connector fetches for the
  consumer. It is taken out of the dataset and never shown in the
  catalog:

  ```json
  { "@id": "weather-stations", "@type": "Dataset", "portitor:source": "https://data.internal.example/weather.csv", ... }
  ```
- Since 1.1 `portitor:source` may also be an object in your own object
  storage, written `s3://{bucket}/{key}` (bucket in lower case, the key
  as stored). The connector reads it with its own keys
  ([Object storage and push transfers](#object-storage-and-push-transfers));
  the consumer sees an ordinary pull, and the keys never leave your
  connector.
- A dataset offers push when one of its distributions has the format
  `HttpData-PUSH`, next to (or instead of) `HttpData-PULL`.
- An offer in the datasets file has no `target`, `assigner` or
  `assignee`.
- Since 1.4 a dataset may have `portitor:accessPolicy`: who may see it
  in the catalog (ADR 0019, amendment in 1.4). It has only permissions,
  read as an offer's, with `dateTime` and credential constraints. A
  dataset whose access policy does not hold for the caller is left out
  of the catalog, and a request for it is answered as for an unknown
  dataset. A dataset without one is shown to every member. The access
  policy is never shown in the catalog. A purpose, a prohibition or a
  duty in it is not understood: the dataset is rejected (check `odrl`).
  Since 1.8 a dataset with any other key that starts with `portitor:`,
  such as `portitor:accesspolicy`, is rejected too (check `dsp`): a
  misspelled access policy would show the dataset to every member. So is
  one with a `portitor:` key inside another property, for example
  `portitor:source` on a distribution: it would not be read, and would be
  shown in the catalog.

  ```json
  { "@id": "eu-reports", "@type": "Dataset",
    "portitor:accessPolicy": {"permission": [{"action": "use", "constraint": [
      {"leftOperand": "DataProcessorCredential.processing", "operator": "eq", "rightOperand": "eu"}
    ]}]},
    ... }
  ```

  The provider asks the caller's credential service for the scopes of
  the access policies once per catalog request. The caller's token must
  allow them: on Portitor as consumer, pass them in `additionalScopes`
  of `POST /v1/catalog/request` or `POST /v1/catalog/dataset/request`.
  List the credential types in `PORTITOR_POLICY_CREDENTIALS`, as for
  offers. Those scopes are those of **every** access policy, also of
  datasets hidden from the caller: a member learns which credential
  types your access policies use, but not their values or which
  dataset uses which. Eclipse EDC does not: it asks only for its
  configured scopes on a catalog request
  ([ADR 0019](adr/0019-credential-constraints.md#amendment-in-14-access-policies-trusted-issuers-by-type-negative-operators-accepted-2026-11-27)).
  Do not put a secret in a credential type's name.

  A contract request is checked against the access policy too, as
  Eclipse EDC does: a member that knows the offer's `@id` of a dataset
  hidden from it gets the answer of an unknown offer. The provider asks
  for the scopes of the offer and of the access policy in one query.
  Portitor as consumer grants, in a negotiation's token, only the scopes
  of the offer's constraints. So write the access policy's credential
  constraints into the offer too (or use only the membership, whose scope
  every token grants), or a Portitor consumer cannot meet the access
  policy at negotiation.

### Policies

Offers are minimal ODRL. The full rules are in
[ADR 0009](adr/0009-minimal-odrl-policies.md) and
[ADR 0019](adr/0019-credential-constraints.md); what you need to write
and read offers:

- A permission without constraints permits. Three kinds of constraint
  are understood, and `and`, `andSequence`, `or` and `xone` combine
  them:
  - `dateTime` (when the action is exercised) with `eq`, `neq`, `lt`,
    `lteq`, `gt` or `gteq`, and a date (`2030-12-31`, the whole day) or a
    date and time with a time zone (`2030-12-31T23:59:59Z`);
  - a credential claim, `<CredentialType>.<claim path>` (for example
    `MembershipCredential.role` or `DataProcessorCredential.level.name`),
    with `eq` or `neq` and a text, or `isAnyOf` or `isNoneOf` and a list
    of texts ([Credential constraints](#credential-constraints),
    [Gaia-X compliance](#gaia-x-compliance));
  - since 1.4, `purpose` (or `odrl:purpose`) with `eq` and one purpose,
    or `isAnyOf` and a list of purposes. A purpose is an IRI, written as
    a JSON string. It is a term of the agreement: the consumer's request
    must carry the same purpose, or the negotiation is terminated (terms
    are compared as written). The connector does not check that the
    consumer has the purpose; to ask for proof, add a credential
    constraint, for example on a data permit
    ([ADR 0009](adr/0009-minimal-odrl-policies.md), amendment in 1.4).
    Use the purposes of the Data Privacy Vocabulary's EHDS extension
    (`https://w3id.org/dpv/legal/eu/ehds#`, a draft):

    ```json
    "permission": [{"action": "use", "constraint": [
      {"leftOperand": "purpose", "operator": "eq",
       "rightOperand": "https://w3id.org/dpv/legal/eu/ehds#HealthcareScientificResearch"}
    ]}]
    ```

    An Eclipse EDC provider has no policy function for `odrl:purpose`
    built in.
- **Anything else is refused, never dropped** (fail closed, strict
  reading): for example a `duty` inside a permission, `unit` on a
  constraint or a misspelled key. In your datasets file, that dataset is
  rejected by the harvest (check `odrl`) and the others are harvested.
  In a partner's offer, contract request or agreement, the message is
  answered 400 with the DSP error naming the field, and the negotiation
  does not move. Eclipse EDC ignores such fields, so an offer that EDC
  accepts can be refused here.
- The fields read are `@id`, `@type`, `target`, `assigner`, `assignee`,
  `profile`, `permission`, `prohibition` and `obligation` (and
  `timestamp` on an agreement); `action` and `constraint` in a rule;
  `leftOperand`, `operator` and `rightOperand`, or one of `and`,
  `andSequence`, `or`, `xone`, in a constraint. In a message, an
  offer's `assigner` must be the provider and its `assignee` the
  consumer, when present.
- As provider, the connector agrees only if the requested offer has the
  same terms as the catalog offer with that `@id`, and its constraints
  hold now for the consumer's credentials. Otherwise it terminates the
  negotiation, saying why. It checks the agreement again, with fresh
  credentials, at each transfer request.
- As consumer, it accepts a provider's offer (DSP `OFFERED`) when it
  understands every constraint and its `dateTime` constraints hold. Since
  1.4 it does not evaluate credential constraints, which are about its
  own credentials (as Eclipse EDC): the provider checks them when it
  gets the acceptance, and the consumer's token for the acceptance
  allows their scopes. A credential type not in
  `PORTITOR_POLICY_CREDENTIALS` is not understood, and the offer is
  refused. It verifies an agreement only if it has the terms it asked
  for or accepted and names your participant id as `assignee`.
- Prohibitions and duties are carried into the agreement but not
  enforced.

### Datasets URL

If your organisation keeps its descriptions in a catalogue of its own,
the connector can read them there, without a shared disk (since 1.8,
[ADR 0041](adr/0041-harvest-json-ld-from-a-file-or-url.md)):

```sh
PORTITOR_DATASETS_URL="https://catalogue.internal.example/portitor.jsonld"
PORTITOR_DATASETS_ALLOWED_SOURCES="data.internal.example"   # required with a URL
PORTITOR_DATASETS_URL_TOKEN_FILE=/run/secrets/catalogue-token   # optional
```

**Who can write to that catalogue decides which of the allowed sources
are offered, to whom and under which policy.** Protect it as you would
protect the datasets file, and keep the list of
[allowed sources](#allowed-sources) short.

- The URL answers with a DSP `Catalog` in JSON-LD, one of the two forms
  of the [datasets file](#datasets-file), with the same rules. The JSON
  array is not accepted. Use a catalogue of your own organisation, never
  a central one: central catalogues hold no offers.
- It is an `https://` URL (`http://` only with `PORTITOR_ALLOW_HTTP=true`,
  for tests) without a user name or a password. For an internal
  certificate see [Private CAs](#private-cas). A query is allowed, but
  jobs and logs show the URL without it. `PORTITOR_DATASETS_FILE` cannot
  be set too.
- With a token file, the request carries `Authorization: Bearer <token>`.
  The file is read at each run, so you can replace the token without a
  restart.
- The [block on internal addresses](#internal-addresses) does not apply:
  the URL is your choice.
- **The whole catalog must come in one answer.** A dataset that is not in
  the answer is withdrawn, so a run fails, and the stored datasets stay,
  when the status is not 200 (redirects are not followed), the answer has
  a `Link` header with a next page, is compressed, is larger than 256 MiB,
  breaks off or takes more than 120 seconds, or has no datasets. To offer no datasets
  any more, use a datasets file with `[]`.
- Keep the answer the same while nothing changes (no time stamp, the same
  order): the connector compares its bytes, and any difference makes it
  check every dataset again.
- When the first run after a start fails and there is no dataset to offer
  from an earlier run, the connector starts with an empty catalog and
  tries again after 5 seconds, then after twice as long each time, at
  most 5 minutes.
- **The first download happens before the connector serves**, also its
  health checks. A catalogue that accepts the connection and does not
  answer delays the start by up to 120 seconds, on top of the other start
  checks. Give a Kubernetes `startupProbe` or the start period of Docker's
  health check that time
  ([Health and logs](OPERATING.md#health-and-logs)). A stop during that
  time takes effect when the download ends or the container is killed;
  nothing is lost, as nothing was written yet.

### Allowed sources

Whoever can write the datasets decides which addresses the connector
reads (`portitor:source`), and to whom it offers the data, under which
policy. If they are not the people who run the connector, name the
places data may come from in `PORTITOR_DATASETS_ALLOWED_SOURCES`
(since 1.8,
[ADR 0041](adr/0041-harvest-json-ld-from-a-file-or-url.md), decision 5):

```sh
PORTITOR_DATASETS_ALLOWED_SOURCES="data.example.com,files.internal:8443,s3://my-bucket"
```

- An item is a host (a name or an IP address, IPv6 in brackets) or a
  bucket. A host without a port allows the default port only: 443 for
  `https://`, 80 for `http://`. No wildcards, no paths; an item in
  another form stops the start. Names are compared as they are written,
  they are not resolved.
- A dataset whose `portitor:source` names another host or bucket is
  rejected (check `dsp`); its previous version, if any, stays.
- When you change the list, the stored datasets are checked again at the
  start. One whose stored source is no longer on the list is hidden: no
  new contract. Transfers under agreements already made keep working, and
  keep reading that source.
- With several containers on one database, one that still runs with the
  old list can bring such a dataset back (when the datasets change, when
  it starts, or when it takes a new bundle), until the next harvest run of
  a container with the new list. In the same way it can hide a dataset
  that a longer new list allows, until the next start of a container or
  change of the datasets. To change the list
  without this, stop every container before you start the new ones.
- With a datasets file the setting is optional: without it any source is
  allowed, as before 1.8. With a [datasets URL](#datasets-url) it is
  required.

### Dataset harvest

The datasets come from a source outside the connector into a read copy
in its database (ADR 0020). The source is the
[datasets file](#datasets-file) (`PORTITOR_DATASETS_FILE`) or, since 1.8,
a [datasets URL](#datasets-url) (`PORTITOR_DATASETS_URL`). What follows
says "the file" for both.

- A run happens at start, before the DSP port serves, so the catalog is
  ready at once; then every `PORTITOR_HARVEST_INTERVAL_SECONDS`. One run
  at a time: a timer tick that finds a run going on is skipped.
- The file is read again at each run. When its SHA-256 is the last run's,
  the run ends `unchanged` and nothing else is touched. To publish a
  change, replace the file; it is taken at the next run (or restart).
  A changed `portitor:source` reaches only transfers that start after
  that run: since 1.2 a transfer keeps the source it started with until
  it ends ([ADR 0028](adr/0028-separate-pluggable-data-plane.md),
  note added in 1.2).
- Each dataset is checked on its own: JSON object, DSP `Dataset` form,
  the DSP catalog rules, offers with only the policy terms and ODRL
  constraints the connector reads ([Policies](#policies)), a valid
  `portitor:source` and, with a bundle, the SHACL shapes for its
  `dct:accessRights` level. A dataset that passes is added or updated. A
  dataset that fails is rejected with its error; its previous good
  version, if any, stays in the catalog.
- Two datasets with the same `@id`: the first is used, the others are
  rejected.
- A dataset that is no longer in the file is **withdrawn**: it leaves the
  catalog and new contract requests for it are refused. Transfers under
  agreements already made keep working. If it comes back and passes, it
  is active again.
- A file that cannot be read, or is in neither form of the
  [datasets file](#datasets-file), makes the run
  `failed`: the copy stays as it was. On a first start with no copy, the
  catalog is empty and the connector still starts.
- When the rules change (a new bundle version, another public URL,
  another `PORTITOR_POLICY_CREDENTIALS`, another list of
  [allowed sources](#allowed-sources), or a new Portitor version, whose
  checks may differ), the stored datasets are checked
  again at start (trigger `bundle`). One that now fails is **hidden**:
  out of the catalog, kept for existing agreements, with the reason
  stored.
- All changes of a run are written in one transaction. The last 100 runs
  are kept.
- Limits: a datasets file larger than 256 MiB makes the run `failed`. A
  run stores the errors of its first 1000 rejected entries (the others are
  counted and logged), and a stored SHACL report keeps its first 50
  results (`resultsNotStored` says how many more).

Each run is a job on the management API (read only, API key):

```sh
curl -s localhost:8081/v1/harvest-jobs -H "authorization: Bearer $(cat key)"       # newest first
curl -s localhost:8081/v1/harvest-jobs/42 -H "authorization: Bearer $(cat key)"    # one job, with its errors
```

A job has `trigger` (`start`, `interval`, `bundle`), `outcome`
(`succeeded`, `partial`, `unchanged`, `failed`), `counts` (`seen`,
`added`, `updated`, `unchanged`, `withdrawn`, `rejected`) and a one-line
`summary`. Each error names its `position` in the file, the `datasetId`
if readable, the `check` that failed (`json`, `dsp`, `odrl`, `shacl`), the
`message` and, for SHACL, the `report`. Pages: `?limit=1..100`, then
`?after=<next>`. Described in
[api/management-openapi.json](api/management-openapi.json).

For a strict start, make your start-up probe check that the latest
job's `outcome` is `succeeded`.

### Schema and vocabulary bundle

A dataspace authority can publish a signed bundle of SHACL shapes, code
lists and JSON-LD contexts (ADR 0005); the demo bundle has HealthDCAT-AP
([versions](ARCHITECTURE.md#specification-versions)). With a bundle the connector checks each harvested dataset
against the shapes for its `dct:accessRights` value and, if the bundle
has message shapes, DSP negotiation and transfer messages against them,
with Portitor's own SHACL Core engine (`portitor-shacl`). A dataset that
passes is served with
`"dct:conformsTo": {"@id": "<the bundle's profile>", "@type": "dct:Standard"}`.
Without `PORTITOR_BUNDLE_URL` and `PORTITOR_BUNDLE_AUTHORITY` nothing is
checked against shapes.

**Taking a version**

- The connector downloads `manifest.json` and `manifest.jws` first. It
  checks the signature (ES256) with the bundle key listed in the
  authority's `did:web` document (`<did>#bundle-key`, under
  `assertionMethod`), the version and the authority, then downloads each
  file and checks its SHA-256. A bundle signed with any other key of the
  authority, such as its credential key, is refused. Limits: 1 MiB for
  the manifest, 64 MiB per file, 256 MiB in all, 120 s per download.
- New versions are pulled, never pushed: at start and every
  `PORTITOR_BUNDLE_REFRESH_SECONDS` the connector reads `latest.json`.
  A newer version is checked as above and put in use without a restart;
  then the stored datasets are checked again (those that fail are
  hidden) and the datasets source is harvested again. Each check is a
  run in `GET /v1/harvest-jobs`, with `"kind": "bundle"`. A fixed
  `PORTITOR_BUNDLE_VERSION` never changes while the connector runs; the
  manifest must have exactly that version.
- The connector never goes back to a version issued before the one in
  use (two exceptions, only while that version is not trusted:
  [ADR 0043](adr/0043-bundle-expiry-and-key-rotation.md), decision 10), which it remembers in the cache. A version that cannot be taken
  (unreachable, refused, older) leaves the version in use and the run
  is `failed` with the reason. At start, with `latest`, the version in
  use before is read back from the cache if the newest cannot be taken.
  The order comes from the manifest's `issued` (`dcterms:issued` in
  W3C DCAT 3), a UTC date and time to the second.
- **To change `PORTITOR_BUNDLE_AUTHORITY`** (also when the authority only
  gets a new DID): stop all replicas, delete the rows of the tables
  `bundle_in_use` and `bundle_pointer`, empty `PORTITOR_BUNDLE_CACHE_DIR`, and start with the new
  settings. The recorded version and pointer belong to the old authority; since 1.8 a
  version of the new one with the same name would stop the start.
- Since 1.8 no new version is taken while the authority's DID document
  cannot be read, and a run that could not read it is `failed`.
- Since 1.8 a new version issued in the future is refused, and so is other
  content under the name of the version in use: a published version never
  changes. An authority that rebuilds a version must give it a new name.
- **Signed pointer** ([ADR 0043](adr/0043-bundle-expiry-and-key-rotation.md),
  since 1.8). When the authority's DID document lists a pointer key, the
  connector reads `latest.jws` instead of `latest.json`. That pointer
  expires, so a new version that someone holds back is noticed. When it has
  expired, is missing or cannot be used, the bundle is **stale**: the
  connector keeps its rules and takes no new version. You see it in an ERROR
  line, in the gauge `portitor.bundle.stale` and in the bundle run, which is
  `failed`. It goes on working; the health check does not fail. A connector
  without any version yet takes the one that an expired pointer names, and
  does not start without a pointer it can use. Keep
  `PORTITOR_BUNDLE_REFRESH_SECONDS` well below the pointer's life (a few days,
  as the authority chose). What to do:
  [OPERATING](OPERATING.md#the-bundle-is-stale).
- **When the authority changes its bundle key**
  ([ADR 0043](adr/0043-bundle-expiry-and-key-rotation.md), since 1.8), the
  connector checks at the next run whether the new key signed the version
  in use. If it did not, or the authority does not have that version any
  more (HTTP 404), the version is **not trusted**. Its rules stay in
  force, as no rules would be worse. You see it in an ERROR line, in the
  gauge `portitor.bundle.not_trusted` and in the bundle run, which is
  `failed`. It ends when the authority signs the version after all, or the
  connector takes another one that the new key signed: a later one, or an
  older one that the signed pointer names. What to do:
  [OPERATING](OPERATING.md#the-bundle-in-use-is-not-trusted).
- The verified bundle is kept in `PORTITOR_BUNDLE_CACHE_DIR`; keep it on
  the `/data` volume. The cache is used only when the authority's host
  or DID document cannot be reached; its files and signature are then
  checked again, with a warning.
- These stop the start: a bundle that was read but fails a check
  (signature, key, authority, version or a digest; the cache does not
  replace it, except for a fixed version that is the one in use, since
  1.8: with a copy of it the connector starts, with an error in the log,
  when the authority's key did not sign it); a bundle that cannot be loaded at all (no download and no
  usable cache); and one whose shapes, vocabulary or contexts the
  connector cannot use (for example a SHACL term the engine does not
  implement). The log line `portitor-connector stopped` says why. Start
  the connector after the authority's issuer, or let it restart.

**A file with a role this version does not know is skipped** (ADR 0005).
A later version of the format may add roles, for example policy shapes.
The connector does not download such a file and does not use it; the
other files are used as before.

- You see it in three places: one WARN line for each file
  (`bundle file skipped: ...`, with `path` and `role_type`), the gauge
  `portitor.bundle.file.skipped`, and the bundle run in
  `GET /v1/harvest-jobs`, whose summary ends with
  `N files skipped (unknown role, ...)`.
- **The limit: a connector that skips a new kind of rule does not
  enforce it.** Upgrade the connector to enforce it, and do so while the
  authority's bundle address answers: the cached copy does not hold the
  skipped file, so after the upgrade the connector needs the authority's
  server once (the start stops if it cannot be reached and there is no
  other usable copy).
- A bundle in which the connector knows no role at all is refused like
  any invalid bundle (the version in use stays; with no version, the
  start stops). A role type that is a known one in other letter case
  (`Messages` for `messages`) is taken as a mistake and the bundle is
  refused. Everything else in a manifest is read strictly: a field the
  format does not have is an error.
- A skipped file may have any media type (`type/subtype`, RFC 6838); a
  file with a role the connector knows must be `text/turtle`,
  `application/n-triples` or `application/ld+json`.

**What is checked**

- Datasets are checked as the catalog serves them: read with the DSP
  context only. With a bundle, each dataset needs an absolute IRI as
  `@id` (JSON-LD drops a relative one, and with it every statement about
  the dataset) and a `dct:accessRights` IRI the bundle has shapes for;
  otherwise it is rejected.
- The catalog's `@context` is always the DSP 2025-1 context alone. The
  connector never fetches a JSON-LD context from the network: it has its
  own copy of the DSP 2025-1 contexts, and a bundle's `context` files
  serve only to read DSP messages whose `@context` names their URL. A
  message that names any other context URL is refused when the bundle
  has message shapes.
- Message rules: an inbound negotiation or transfer message that breaks
  them is answered 400 with the DSP error, and nothing changes; an
  outbound one is not sent and the negotiation or transfer ends (logged
  as `message breaks the dataspace's message rules; not sent, ...`).
  Catalog requests are not checked.
- The engine checks the SHACL Core subset of `portitor-shacl`.
  `sh:extends` and `sh:shape` are ignored with a warning, so DCAT-AP's
  "date or date and time" check on `dct:issued` and `dct:modified` is not
  done. Class targets apply only to nodes typed in the dataset itself.

**Writing datasets for HealthDCAT-AP**

Write HealthDCAT-AP datasets as DSP 2025-1 `Dataset` objects, as in
[examples/healthdcat-datasets.json](../examples/healthdcat-datasets.json).
Use the `dct:`, `dcat:`, `odrl:`, `xsd:` and `dspace:` prefixes of the
DSP context, and write every other term as a full IRI, for example
`"https://data.health.europa.eu/healthdcat-ap/ns/health/healthCategory"` or
`"@type": "http://xmlns.com/foaf/0.1/Agent"`. Other prefixes are not
supported
([ADR 0005](adr/0005-schema-and-vocabulary-registry.md) says why). A
prefixed name the DSP context does not know is read as an IRI of its own
(`healthdcatap:hdab` is not
`https://data.health.europa.eu/healthdcat-ap/ns/health/hdab`), so the
shapes do not see it.

Use the namespace of the release in your authority's bundle. Up to
release 8 it is `http://healthdataportal.eu/ns/health#`; from release 9
it is the one above. The shapes of one release do not see the terms of
the other, so a dataset must change when the authority moves its bundle
from release 8 to 9; until then the connector does not offer it. In
release 9 a `geodcatap:custodian` also needs
`healthdcatap:trustedHealthDataHolder`, `true` or `false`
([changelog](https://data.health.europa.eu/healthdcat-ap/releases/release-9/changelog.html)).

DSP 2025-1 and DCAT-AP do not agree on everything:

- The DSP context makes `dcat:endpointURL` a text, while DCAT-AP needs an
  IRI.
- `"format": "HttpData-PULL"` is not an IRI, so JSON-LD drops it when the
  dataset is turned into RDF; DCAT-AP shapes do not see it.
- DSP's examples have no `dcat:accessURL` on a `Distribution` and no
  `dct:title` on a `DataService`; DCAT-AP requires both. Give each
  distribution a `dcat:accessURL`.

### Trusted issuers by type

Since 1.4 ([R-48](RISKS_AND_TECHNICAL_DEBTS.md#r-48)).
`PORTITOR_TRUSTED_ISSUERS` names the issuers you trust.
`PORTITOR_TRUSTED_ISSUER_TYPES` limits some of them to the credential
types they may issue, as Eclipse EDC does with
`edc.iam.trustedissuer.<alias>.supportedtypes`. Set the same value on
your connector and your identity.

```sh
PORTITOR_TRUSTED_ISSUERS=did:web:authority.example,did:web:hdab.example
PORTITOR_TRUSTED_ISSUER_TYPES=did:web:hdab.example=DataPermitCredential
```

- Here the authority issues every type, and the HDAB only data permits:
  a `MembershipCredential` from the HDAB is skipped as if its issuer
  were not trusted.
- An issuer trusted for two types is named twice:
  `did:web:hdab.example=DataPermitCredential,did:web:hdab.example=ResearcherCredential`.
- An issuer the setting does not name keeps every type, as before 1.4.
  This default changes in 2.0
  ([TD-74](RISKS_AND_TECHNICAL_DEBTS.md#td-74)): name every issuer now.
- Each DID named must be in `PORTITOR_TRUSTED_ISSUERS`, or the
  component does not start.
- A credential has several types. As in EDC, a limited issuer must be
  trusted for each of them except `VerifiableCredential`: a credential
  typed `DataPermitCredential` and `MembershipCredential` needs both.
- On the identity, an issuer may deliver and offer only the types it is
  limited to; anything else gets `400` with the reason.
- A type holds no `:`, `=` or space, or the component does not start.
  So a prefixed type such as `gx:LegalPerson` cannot be listed: a
  limited issuer is never trusted for one. On the connector, a
  `gx:LegalPerson` from a limited issuer then takes the Gaia-X checks
  ([Gaia-X compliance](#gaia-x-compliance)), and is skipped unless a
  compliance credential of the same presentation names it.

### Credential constraints

An offer may admit only consumers with a credential claim (ADR 0019),
for example only data processors in the EU:

```json
"permission": [{"action": "use", "constraint": [
  {"leftOperand": "DataProcessorCredential.processing", "operator": "eq", "rightOperand": "eu"}
]}]
```

- List each credential type your offers use in
  `PORTITOR_POLICY_CREDENTIALS`, on the provider **and** on consumers:
  `DataProcessorCredential` stands for the scope
  `org.eclipse.dspace.dcp.vc.type:DataProcessorCredential:read`; write
  `DataProcessorCredential=<scope>` for another one. The scope must ask
  for that type. `MembershipCredential` is always there, with its scope
  from `PORTITOR_DCP_SCOPES`.
- The provider derives the scopes from the offer and asks the consumer's
  credential service for them at the contract request, and again at each
  transfer request, so a revoked credential stops new transfers. The
  consumer's token must allow them: Portitor as consumer adds them itself.
- Credentials must come from `PORTITOR_TRUSTED_ISSUERS`, as the
  membership does. Operators: `eq`, `neq` (a text), `isAnyOf`, `isNoneOf`
  (a list of texts). A constraint holds if one of the consumer's
  verified credentials of that type has the claim, as text, and the
  comparison is true; a claim that is missing or not text never grants
  access.
- **`neq` and `isNoneOf` are not deny lists.** They hold if *one* of
  the consumer's credentials of the type has another value. A consumer
  with two credentials of the type, one with the excluded value and one
  without, meets them, and it chooses what it presents. To keep someone
  out, revoke its credential at the issuer, or limit the issuer by type
  ([ADR 0019, "Negative operators are not deny lists"](adr/0019-credential-constraints.md#negative-operators-are-not-deny-lists-r-43);
  [R-43](RISKS_AND_TECHNICAL_DEBTS.md#r-43)).
- An EDC participant needs the same mapping, per type, for example:

  ```yaml
  edc.iam.dcp.scopes.processor.id: "processor-scope"
  edc.iam.dcp.scopes.processor.type: "POLICY"
  edc.iam.dcp.scopes.processor.prefix.mapping: "DataProcessorCredential"
  edc.iam.dcp.scopes.processor.value: "org.eclipse.dspace.dcp.vc.type:DataProcessorCredential:read"
  ```

  (the key names are those of EDC v1.0.0-RC8,
  `DynamicDcpScopeConfigurationExtension`; the EDC interop run sets them
  in `scenarios/edc-interop/config/edc-controlplane.properties`. The Minimum Viable
  Dataspace, commit 17bb5b8, and EDC's own decision record write
  `prefix-mapping`: RC8 reads `prefix.mapping`).

### Gaia-X compliance

An offer may admit only participants that a Gaia-X compliance service
has checked (ADR 0022). The service issues a
`gx:ParticipantComplianceCredential`. Its claim `gx:labelLevel` holds
the label, for example `SC`. A policy reads it like any credential
claim:

```json
"permission": [{"action": "use", "constraint": [
  {"leftOperand": "ParticipantComplianceCredential.gx:labelLevel", "operator": "eq", "rightOperand": "SC"}
]}]
```

Set `PORTITOR_POLICY_CREDENTIALS` on the provider **and** on consumers,
and `PORTITOR_GAIAX_COMPLIANCE_ISSUERS` on the provider:

```sh
PORTITOR_POLICY_CREDENTIALS=ParticipantComplianceCredential
PORTITOR_GAIAX_COMPLIANCE_ISSUERS=did:web:compliance.lab.gaia-x.eu:v2
```

- `ParticipantComplianceCredential` stands for the scope
  `org.eclipse.dspace.dcp.vc.type:ParticipantComplianceCredential:read`.
  Both sides add the `LegalPerson` scope with the same alias and access
  part (here `org.eclipse.dspace.dcp.vc.type:LegalPerson:read`). The
  consumer's identity then presents both credentials.
- `PORTITOR_GAIAX_COMPLIANCE_ISSUERS` lists the compliance services you
  trust. It is separate from `PORTITOR_TRUSTED_ISSUERS`: a compliance
  service is not a dataspace issuer. A consumer does not need it. A
  provider without it admits no one to these offers; the start log
  warns.
- What the provider checks: the compliance credential comes from a
  listed service and is signed with its `assertionMethod` key (PS256 or
  ES256). It is valid now by `validFrom` and `validUntil`, and it must
  have a `validUntil` (the service writes its JWT times in milliseconds,
  so those are ignored). The same
  presentation holds a `gx:LegalPerson` credential whose digest
  (`digestSRI`) the compliance credential lists. That credential is
  issued and signed by the consumer. Its `credentialStatus`, if any, is
  not fetched: the consumer controls that list.
- A compliance credential from a service you do not list is skipped, like
  a credential from an issuer you do not trust: the consumer can still
  use offers that need only other credentials (Gaia-X has several
  clearing houses).
- A `gx:LegalPerson` issued by one of your `PORTITOR_TRUSTED_ISSUERS` is
  an ordinary dataspace credential and checked like any other. Policies
  see Gaia-X credentials only by their Gaia-X type.
- These two credentials are about a credential, not about the
  consumer's DID, so the subject check is skipped for them only. Every
  other credential must still be about the consumer.
- A compliance credential from a listed service that fails a check makes
  its presentation invalid: the consumer is refused, and the log says why (`credential
  refused`). A `gx:LegalPerson` credential that no trusted compliance
  credential names is ignored.
- Only Portitor connectors meet these policies today. EDC applies the
  subject check to every credential, so it refuses the compliance
  credential (ADR 0022).

### Status list cache

The connector checks each partner's credentials against the issuer's
status list on every DSP request. It reuses a status list credential it
fetched for `PORTITOR_STATUS_LIST_CACHE_SECONDS` (default 300 seconds),
by the list's URL, in memory.

- **The trade-off.** A revocation or suspension takes up to that long to
  be seen: a partner whose credential was just revoked is still admitted
  until the cached list is fetched again. With `0` it is seen on the
  next request, at the cost of one fetch per credential status on every
  request. Eclipse EDC reuses status lists for 15 minutes by
  default (`edc.iam.credential.revocation.cache.validity`).
- Only a list that was fetched and verified (signed by the credential's
  issuer, valid now) is reused. A failed fetch or check is not: it is
  tried again on the next request.
- A list is never reused past its own end (`validUntil`, or the JWT's
  `exp`), even if that comes before the configured time.
- The cache is per process: a restart empties it. Presentations and
  tokens are not cached; they are checked on every request (ADR 0016).

### Object storage and push transfers

Since 1.1 ([ADR 0027](adr/0027-push-transfers-and-object-storage.md)).
One S3-compatible object storage per connector, for two uses: datasets
whose `portitor:source` is `s3://{bucket}/{key}`, and, as consumer, the
bucket where data pushed to you lands. Tested with RustFS
(`scenarios/two-party`); the connector uses path-style addresses
(`{endpoint}/{bucket}/{key}`) and AWS Signature Version 4, which RustFS,
MinIO and AWS S3 accept.

- **Settings.** `AWS_ENDPOINT_URL_S3`, `AWS_REGION`,
  `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`
  (the AWS SDK names) and `PORTITOR_PUSH_BUCKET`. Without the keys the
  connector has no object storage: `s3://` sources answer 502 and push
  transfers as consumer are refused. The log line `object storage`
  names the endpoint and the push bucket, never the keys.
- **Checked only with a push bucket.** With `PORTITOR_PUSH_BUCKET` set,
  a start with only one of the two keys, or an `AWS_ENDPOINT_URL_S3`
  that is not an `http(s)` URL, stops. Without it, such `AWS_*`
  variables (perhaps set for another tool, as a 1.0 connector allowed)
  are ignored: one INFO line, `no object storage`, and no object
  storage. If you use `s3://` sources without a push bucket, look for
  that line.
- **Temporary keys.** With keys from AWS STS (an assumed role, for
  example), also set `AWS_SESSION_TOKEN`; it is sent and signed as
  `x-amz-security-token`. The connector reads it once at start, so
  restart it with fresh keys before they expire.
- **The keys.** They follow the AWS rule, not Portitor's `_FILE` rule
  for secrets: inject `AWS_SECRET_ACCESS_KEY` into the container's
  environment from your secret store (Docker or Kubernetes secrets,
  Vault), never write it in a compose file or a shell history. Give the
  connector a key of its own, limited to reading the source buckets and
  writing the push bucket.
- **Create the push bucket first.** The connector does not create
  buckets. Each pushed transfer becomes the object `{consumerPid}` in
  it; a second push for the same transfer replaces it. Uploads go in
  parts of 8 MiB (multipart upload, aborted if anything fails, and when
  the request is cut half-way).
- **Add a lifecycle rule to the push bucket** that aborts incomplete
  multipart uploads after a day (`AbortIncompleteMultipartUpload`, for
  example `DaysAfterInitiation` 1; RustFS and MinIO support it too). An
  upload under way when the connector stops cannot be aborted by it,
  and its parts would otherwise stay in the bucket, and be billed.

**As provider**, nothing else is needed: list `HttpData-PUSH` in the
dataset's distributions. The consumer's transfer request carries its
endpoint (`endpointType`
`https://w3id.org/dspace-sig/profile/http-push`) and a token; once the
transfer is started, the connector sends the data as one `POST` with
`Authorization: Bearer <token>` and the source's `Content-Type`. A 2xx
answer completes the transfer; any other answer, or none, terminates
it, and the reason holds only the status code. The connection to the
endpoint must open within 10 seconds, and the push fails when the
endpoint takes no data and gives no answer for 120 seconds. Suspend or
terminate, by either side, cuts a running push; a start again sends
everything again. A push cut because the membership check could not
finish terminates the transfer.
The consumer's endpoint and token are kept in the database until the
transfer ends, and are never logged or shown. The consumer's membership
is checked before each push and while it runs, as for a download
([Revocation and running transfers](#revocation-and-running-transfers)).

- **The endpoint is an address the consumer chose** (R-17 in
  [RISKS_AND_TECHNICAL_DEBTS](RISKS_AND_TECHNICAL_DEBTS.md#r-17)), like
  the `callbackAddress`: it must be `https://` unless
  `PORTITOR_ALLOW_HTTP` is `true`; redirects are not followed, and the
  answer's body is not read. Internal addresses are refused only with
  the [block](#internal-addresses) on, so turn it on, and keep the egress
  firewall of [Security](#security): it now also guards the data you push.

**As consumer**, set `PORTITOR_PUSH_BUCKET` with the keys, then request
a transfer with `"format": "HttpData-PUSH"`. The connector gives the
provider the address `{PORTITOR_PUBLIC_URL}/push/{consumerPid}` and a
token of 32 random bytes, of which it keeps only the SHA-256 once the
provider has it. The token works for `PORTITOR_DATA_TOKEN_SECONDS` and
only while the transfer is `REQUESTED` or `STARTED`; a start again
gives a new one. Its life counts from your request (or start again),
not from the provider's start: a provider that starts late leaves less
time for the push, so give `PORTITOR_DATA_TOKEN_SECONDS` room for the
provider's delay and the size of the data. The transfer
view shows `objectKey` once data has arrived; the provider completes the
transfer.

- **The receiving route** (`POST` or `PUT /push/{consumerPid}`) is open,
  like `/data`, and checks its own token before it reads the body; every
  refusal is the same 401. It is not subject to
  `PORTITOR_MAX_REQUEST_BYTES` nor to the request time limit, since a
  dataset can be large: let your reverse proxy pass large, long
  requests on `/push/` (for nginx, `client_max_body_size 0;` and a long
  `proxy_read_timeout` in that `location`), and limit them there if you
  need a bound. It has limits of its own: one upload at a time per
  transfer (a second one gets 409), at most 8 at once in all (one more
  gets 503; each holds up to 8 MiB in memory), and a body that sends
  nothing for 120 seconds is cut: the upload is aborted, the answer is
  400, and the audit line says `cut`.

### Revocation and running transfers

From 1.1 a provider checks the consumer's membership again for every
use of the data, not only when the transfer is asked for (ADR 0027).
When the consumer asks for a transfer, the provider keeps the issuer,
the end of validity and the `credentialStatus` of each of its
`MembershipCredential`s with the data flow. Then:

- **On every `/data` request** it checks them again, without the
  consumer: the issuer is still trusted, the credential has not
  expired, no status bit is set. A revocation is therefore seen on the
  next request after at most `PORTITOR_STATUS_LIST_CACHE_SECONDS` (the
  same delay as for DSP requests). The request is refused with 401, the
  transfer is ended (the provider sends the DSP termination) and the log
  says why.
- **While a download runs** it checks again every
  `PORTITOR_STATUS_LIST_CACHE_SECONDS`, but at least every 60 seconds
  and at most every 5. On a revocation the download is cut and the
  transfer ended. So a running download can last up to the cache time
  plus 60 seconds after a revocation, with the default cache 300 + 60.
- **A check that cannot finish** (a status list or the issuer's DID
  document does not answer) refuses the request, or cuts the download,
  but keeps the transfer: the next request may pass.
- **Transfers started before 1.1** have no membership kept. They are
  served as in 1.0 until their token expires (at most
  `PORTITOR_DATA_TOKEN_SECONDS`), and logged once per flow. A 1.1
  transfer with no membership kept is refused.

A partner whose membership was revoked can still end a transfer it
shares with you: a `TransferTerminationMessage` is accepted from a
caller with a valid DCP token who is the transfer's counter-party, and
logged (TD-47, [ADR 0016](adr/0016-dsp-caller-authentication.md),
amended in 1.1). Every other message from it is refused.

### Management API

Through the management API you read the harvest jobs
([Dataset harvest](#dataset-harvest)), and your own systems read a
provider's catalog and start and follow negotiations and transfers as
consumer. It is not part of DSP, so it has its own port
(`PORTITOR_MANAGEMENT_BIND`) and is off unless
`PORTITOR_MANAGEMENT_API_KEY_FILE` or, since 1.7, the
`PORTITOR_OAUTH2_*` settings are set. Every call
needs `Authorization: Bearer <key>`, or `Authorization: Bearer <access
token>` of a person or application with the right scope ([Users and
roles](#users-and-roles)), except `/v1/openapi.json`,
`/health` and the health checks. The examples below use the key. Every route and field is described in
[api/management-openapi.json](api/management-openapi.json), which the
connector also serves at `GET /v1/openapi.json`. The identity and the
issuer have their own management APIs, described in their steps.

First read the provider's catalog. You need no token of your own: the
connector gets one from its STS, as for every DSP request it sends.

```sh
curl -s -X POST localhost:8081/v1/catalog/request \
  -H "authorization: Bearer $(cat key)" -H 'content-type: application/json' -d '{
  "counterPartyAddress": "https://provider.example/dsp/2025-1",
  "counterPartyId": "did:web:provider.example",
  "protocol": "dataspace-protocol-http:2025-1"}'
```

The answer is the provider's catalog as it came; each dataset lists its
offers in `hasPolicy`. `POST /v1/catalog/dataset/request` returns one
dataset, by its `@id`. Both request bodies follow Eclipse EDC's
management API (`/v4/catalog/request`, EDC v1.0.0-RC8), so a client
written for EDC can send the same body. What Portitor does with each
member (`querySpec` is refused, for example) is in the `CatalogRequest`
and `DatasetRequest` schemas of the OpenAPI file. Both take the
optional `additionalScopes` (EDC's `DatasetRequest` does not): scopes
added to the token, for a provider that shows a dataset only to holders
of a credential (an access policy, [Datasets file](#datasets-file)).

If the provider refuses, cannot be reached or sends something else, the
answer is 502 and its `detail` says which (for example `the provider
answered HTTP 401 Unauthorized`). The limits of these two calls, and
their other 502 cases, are under [Known limits](#known-limits).

Then negotiate, with an offer copied unchanged from the catalog (the
provider agrees only to the catalog's terms):

```sh
curl -s -X POST localhost:8081/v1/negotiations \
  -H "authorization: Bearer $(cat key)" -H 'content-type: application/json' -d '{
  "counterPartyAddress": "https://provider.example/dsp/2025-1",
  "counterPartyId": "did:web:provider.example",
  "datasetId": "air-quality",
  "offer": {"@id": "air-quality:offer:until-2030", "@type": "Offer",
            "permission": [{"action": "use", "constraint": [{"leftOperand": "dateTime",
              "operator": "lteq", "rightOperand": "2030-12-31"}]}]}}'
```

`GET /v1/negotiations/{consumerPid}` returns the negotiation; it holds
the agreement once `state` is `FINALIZED`. From 1.5 it also shows when it
started and last changed (`createdAt`, `updatedAt`) and, once it is
`TERMINATED`, why: `termination` with who sent it (`by`) and the DSP
termination's `code` and `reason`. Then request a transfer under
that agreement, wait for `STARTED`, and fetch the data yourself with the
token from the data address (pull transfer,
[ADR 0014](adr/0014-transfers-as-consumer.md)):

```sh
curl -s -X POST localhost:8081/v1/transfers \
  -H "authorization: Bearer $(cat key)" -H 'content-type: application/json' \
  -d '{"agreementId": "urn:uuid:..."}'
curl -s localhost:8081/v1/transfers/urn:uuid:... -H "authorization: Bearer $(cat key)"
# dataAddress.endpoint, and the "authorization" endpoint property as a bearer token:
curl -s https://provider.example/data/... -H "authorization: Bearer <token>"
curl -s -X POST localhost:8081/v1/transfers/urn:uuid:.../completion \
  -H "authorization: Bearer $(cat key)"
```

To pause access without ending the transfer (since 1.1), suspend it
with `POST /v1/transfers/{consumerPid}/suspension`; the provider's data
plane refuses the token until you start it again with `POST
/v1/transfers/{consumerPid}/start`. The token of a pull stays the same;
the provider sends no new one (a push gets a new one). Either call
answers 202 at once; the state changes once the provider acknowledges the message, and a call while
another message is on its way gets 400. Start works whichever party
suspended the transfer (DSP 2025-1).

`format` defaults to `HttpData-PULL`. With `"format": "HttpData-PUSH"`
(since 1.1) the provider sends the data to your connector, which stores
it in your push bucket ([Object storage and push
transfers](#object-storage-and-push-transfers)): wait for `objectKey` in
the transfer, then read that object from your bucket. The two list calls
(`GET /v1/negotiations`, `GET /v1/transfers`) return up to 100 entries
at a time (`?after=`, `?limit=`).

As provider (1.1), you read the transfers your connector runs and end
one on your own (ADR 0027):

```sh
curl -s localhost:8081/v1/provided-transfers -H "authorization: Bearer $(cat key)"
curl -s -X POST localhost:8081/v1/provided-transfers/urn:uuid:.../termination \
  -H "authorization: Bearer $(cat key)"
```

The termination answers 202: access ends at once (the data flow is
terminated and every running download of it is cut), and the DSP
termination goes to the consumer in the background. The view shows the
consumer's DID (`counterPartyId`), never the data token or its hash.

From 1.6 a transfer's view, as consumer and as provider, also shows
when it was requested and last changed (`createdAt`, `updatedAt`) and,
once it is `TERMINATED`, why: `termination` with who sent it (`by`) and
the DSP termination's `code` and `reason`, as for negotiations (TD-81).

From 1.6 the provider also suspends, starts again and completes a
transfer, with the consumer's route names
([TD-11](RISKS_AND_TECHNICAL_DEBTS.md#td-11)):
`POST /v1/provided-transfers/{providerPid}/suspension`, `/start` and
`/completion`, no body. Each answers 202 and changes the data flow at
once; the DSP message goes to the consumer in the background, and the
state changes once the consumer acknowledges it. A suspension cuts
every running download and push and refuses the token. A start again
gives a pull transfer a new token, sent in the start message (DSP
2025-1 requires a `dataAddress` there); the old token stays refused. A
push transfer sends its data again from the start. A completion lets a
running download finish and refuses new ones. A call while another
message is on its way, or in a state that does not allow the step, gets
400; a call while another one changes the transfer gets 503.

## Security

- **Caller authentication (DCP, ADR 0016).** Every DSP endpoint, the
  consumer callbacks included, needs a self-issued ID token in
  `Authorization: Bearer`. The connector checks it, asks the caller's
  credential service for its presentations, and accepts the caller only
  with a valid `MembershipCredential` from a DID in
  `PORTITOR_TRUSTED_ISSUERS` whose subject is the caller, not revoked or
  suspended (the status list must be signed by the same issuer). Only
  `/.well-known/dspace-version`, `/health`, the data plane and, since
  1.1, the receiving route `/push` are open (they have their own
  tokens).
  - One credential from a trusted issuer that fails its checks (revoked,
    expired, bad signature, status list not readable, about someone
    else) makes its presentation invalid and refuses the caller, even
    next to a valid membership credential (DCP v1.0.1, 5.4.3, step 8);
    the log names it (`credential refused`, INFO). From 1.4 a Portitor
    identity stops presenting a credential its status list revokes
    ([Getting a credential](#getting-a-credential), "Revoked
    credentials"). Credentials from other issuers are skipped.
  - A refused caller gets a DSP error that says only "unauthorized":
    HTTP 404 on the negotiation and transfer routes (DSP 2025-1 HTTPS
    bindings, "Unauthorized Access"; Eclipse EDC does the same), HTTP
    401 on the catalog routes. The reason is in your log (`DSP request
    refused: caller not authenticated`, WARN).
  - When the check cannot finish because a server it fetches from does
    not answer, or answers 408, 429 or 5xx, the answer is HTTP 503, so
    the partner tries again later.
  - Each negotiation and transfer is bound to the DID that started it:
    another caller is told it does not exist.
- **Limits against abuse.** Tokens valid for more than an hour are
  refused (both components), and at most 100,000 used token ids are
  remembered; when that is full, new tokens are refused until old ones
  expire (log reason `too many token ids in use`). The connector checks
  only credentials from trusted issuers, reads at most 8 presentations of
  16 credentials with 4 status entries each, and gives up on a caller
  after 20 s. On the public ports each request gets 60 s and at most 256
  are worked on at once; the others wait, and a request over time gets
  HTTP 503 (log `request took too long or waited too long`, WARN).
- **Request size limits (R-18).** Each port takes request bodies up to
  its setting, 2 MiB by default. These routes, whose messages are small
  by specification, have a fixed limit of 64 KiB, or the port's limit
  when that is lower:
  - connector: `POST /dsp/2025-1/catalog/request`; `POST
    /dsp/2025-1/negotiations/{providerPid}/events`,
    `/agreement/verification` and `/termination`; `POST
    /dsp/2025-1/transfers/{providerPid}/suspension`, `/completion` and
    `/termination`; and the same messages on the consumer callbacks
    (`/dsp/2025-1/callback/negotiations/{consumerPid}/events` and
    `/termination`, `/dsp/2025-1/callback/transfers/{consumerPid}/suspension`,
    `/completion` and `/termination`);
  - identity: `POST /sts/token`;
  - issuer: `POST <issuer service>/credentials`.

  A larger body gets HTTP 413 with a problem body (log `request body too
  large`, INFO). A request that declares its length (`Content-Length`)
  is refused before its body is read; a body without a declared length
  is read by the handler, after the DSP caller check, and refused once
  it goes over the limit. Data plane answers are streamed and have no
  size limit.
- **Trusted issuers.** Whoever controls a DID in
  `PORTITOR_TRUSTED_ISSUERS` can admit any participant. List only your
  dataspace's issuers.
- **Bundle (ADR 0005).** The connector trusts only a bundle signed with
  the bundle key that the authority's `did:web` document lists
  ([bundle](#schema-and-vocabulary-bundle)). The bundle key is separate
  from the issuer's credential key, and the issuer holds only its public
  part. Shapes, code lists and contexts are never fetched from the
  network apart from the authority's signed bundle, and no Portitor
  binary parses RDF/XML.
- **Outbound calls.** The connector POSTs to the `callbackAddress` that the
  partner chooses and, since 1.1, sends pushes to the endpoint the
  consumer chooses. Only `https://` is allowed, but internal addresses are
  refused only with the [block](#internal-addresses) on, which is off by
  default in 1.x. Turn it on, and put the connector in a network zone where it cannot
  reach internal services it should not call (egress firewall or network
  policy). It also calls your object storage at `AWS_ENDPOINT_URL_S3`,
  an address you choose ([R-17](RISKS_AND_TECHNICAL_DEBTS.md#r-17)).
- **Management API.** It can read catalogs and start negotiations and
  transfers in your name (each call sends a request, with a token of
  yours, to the address the caller gives), and it shows the data access tokens of your transfers, so treat its
  key like a password: a file readable only by the connector, mounted from
  your secret store, at least 32 characters. Only an HMAC of the key is
  kept in memory, and keys are compared in constant time. The port speaks
  plain HTTP: keep it on a private network or behind TLS, and never on the
  public proxy. To change the key, replace the file and restart. The
  key is an opaque string, and so is the data plane token of a
  transfer: your systems must not parse them, and a 1.x release may
  accept or issue other forms ([STABILITY](STABILITY.md)). This holds
  for the keys of the identity and the issuer too. Since 1.7 people and
  applications can use their own access tokens instead, with only the
  rights of their role, and the `dataAddress` shown only to those with
  `management-api:edrs:read`; keep the key for break-glass
  ([Users and roles](#users-and-roles)).
- **Health checks and telemetry.** The health checks answer
  without a key and name what failed, so keep the management port on
  an internal network, as for the management API. Traces and metrics
  are off by default. Spans name your partners' hosts and the DSP
  process ids, so send them only to a receiver you control, over
  `https://` when it is not on your internal network, with its key in
  `OTEL_EXPORTER_OTLP_HEADERS`. Your data sources and
  the datasets URL receive a `traceparent` header with telemetry on; partners never do
  ([Traces and metrics](OPERATING.md#traces-and-metrics)).
- **The database holds access tokens.** As consumer, the connector
  keeps the data address of each usable transfer, token included, in
  its database until the transfer ends (ADR 0014). Since 1.1 it
  also holds push tokens: as consumer, our push token in the transfer
  request until the provider has it (then only its SHA-256); as
  provider, the consumer's push token and endpoint until the transfer
  ends ([R-19](RISKS_AND_TECHNICAL_DEBTS.md#r-19)). Protect the
  database, its password and its backups like the management key.
- Do not set `PORTITOR_ALLOW_HTTP=true` outside development and tests.
- Report vulnerabilities as described in [SECURITY.md](../SECURITY.md).

## Rate limits per client

The public ports limit requests in all: 256 worked on at once, 60
seconds each ([Security](#security), "Limits against abuse"). They do
not limit each partner, so one partner, authenticated or not, can take
the capacity the others need
([R-45](RISKS_AND_TECHNICAL_DEBTS.md#r-45)). Limit each client at your
reverse proxy, which terminates TLS in front of the public port anyway
([Rules for all three components](#rules-for-all-three-components)).

What to key the limit on:

| Key | Strength | Weakness |
|---|---|---|
| The client's address (`$binary_remote_addr`) | Cannot be forged over TCP; works for every request, also those without a token | Partners behind one NAT or egress proxy share one limit; an IPv6 client can change address. Behind a load balancer, take the client's address from it first ([`ngx_http_realip_module`](https://nginx.org/en/docs/http/ngx_http_realip_module.html)) |
| The client certificate (`$ssl_client_fingerprint`) | Verified by the proxy: one limit per partner, whatever its address | Only where the data space gives partners certificates for mutual TLS. DSP and DCP do not ask for it: partners authenticate with tokens |
| A token claim: the DCP token's `iss` (the partner's DID), or the access token's `sub` on a management API | One limit per partner or person, as R-45 asks | nginx without NGINX Plus cannot check the signature, so the claim is what the caller says: a caller can name another partner's DID and use up that partner's limit at your proxy, or change the claim on each request. Portitor still refuses the forged token behind it. Use it only together with the address limit |

A DCP token is made for one request (its `jti` is used once), so the
token itself is no key; its `iss` is. The data plane's `/data` tokens
and the `/push` tokens are not the partner's JWT: limit those routes by
address, and limit the downloads running at once
([`limit_conn`](https://nginx.org/en/docs/http/ngx_http_limit_conn_module.html)),
because a download is not limited once its answer has started
(SECURITY-ASSURANCE, F-10).

An example with nginx: a limit per address on every route, per
partner DID on `/dsp/`, and per client certificate where one is
presented. A request whose key is empty (no token, no certificate) is
not counted in that zone
([`limit_req_zone`](https://nginx.org/en/docs/http/ngx_http_limit_req_module.html#limit_req_zone)),
so the address limit still holds for it. Over the limit, nginx answers
429 (`limit_req_status`); by default it would answer 503. The rates are
examples: measure your partners' traffic first, and keep the partner
limit above what one connector sends in a busy minute (a catalog
request, a negotiation and a transfer are a few requests each, the
callbacks included).

`/etc/nginx/partner.js` (the [njs](https://nginx.org/en/docs/njs/)
module, in the official nginx images):

```js
// The `iss` claim of the bearer token, NOT verified: Portitor checks
// the token after the proxy. In a DSP request it is the partner's DID
// (DCP v1.0.1, self-issued ID token). Empty when there is no JWT.
function issuer(r) {
    const header = r.headersIn['Authorization'] || '';
    const match = /^Bearer [A-Za-z0-9_-]+\.([A-Za-z0-9_-]+)\.[A-Za-z0-9_-]*$/.exec(header);
    if (!match) {
        return '';
    }
    try {
        const claims = JSON.parse(Buffer.from(match[1], 'base64url').toString());
        return typeof claims.iss === 'string' ? claims.iss.slice(0, 200) : '';
    } catch (e) {
        return '';
    }
}

export default { issuer };
```

`/etc/nginx/nginx.conf`:

```nginx
load_module modules/ngx_http_js_module.so;

events {}

http {
    # the partner's DID, from the token (partner.js); empty without a JWT
    js_import partner from /etc/nginx/partner.js;
    js_set $partner_did partner.issuer;

    # 1. per address: every request, also those without a token
    limit_req_zone $binary_remote_addr zone=per_address:10m rate=20r/s;
    # 2. per partner, by the DID the token names (not verified here)
    limit_req_zone $partner_did zone=per_partner:10m rate=10r/s;
    # 3. per client certificate, when partners present one (mTLS)
    limit_req_zone $ssl_client_fingerprint zone=per_certificate:10m rate=10r/s;
    # downloads running at once, per address
    limit_conn_zone $binary_remote_addr zone=downloads_per_address:10m;
    limit_req_status 429;
    limit_conn_status 429;

    upstream connector {
        server 127.0.0.1:8080; # the connector's public port
    }

    server {
        listen 443 ssl;
        server_name connector.example.org;
        ssl_certificate /etc/nginx/tls/server.pem;
        ssl_certificate_key /etc/nginx/tls/server.key;
        # only for limit 3: ask for a certificate of the partners' CA
        ssl_client_certificate /etc/nginx/tls/partners-ca.pem;
        ssl_verify_client optional;

        # DSP: catalog, negotiations, transfers
        location /dsp/ {
            limit_req zone=per_address burst=40 nodelay;
            limit_req zone=per_partner burst=20 nodelay;
            limit_req zone=per_certificate burst=20 nodelay;
            proxy_pass http://connector;
        }
        # data plane pulls and the push receiving route: their tokens
        # are not the partner's JWT, so per address only
        location ~ ^/(data|push)/ {
            limit_req zone=per_address burst=10 nodelay;
            limit_conn downloads_per_address 4;
            proxy_pass http://connector;
            proxy_buffering off;
        }
        location / {
            limit_req zone=per_address burst=40 nodelay;
            proxy_pass http://connector;
        }
    }
}
```

Tested on 2026-12-03 in the nginx image the hdab-intermediary scenario
pins (`nginx -t`, then requests with made-up tokens): two partner DIDs
from one address had separate limits, and after about 20 quick
requests (the burst) one partner got 429 while the other still got
200. Without mTLS, leave out limit 3 and
the two `ssl_client_*` lines. Put the identity's public port (DID
document, STS, credential service) and the issuer's behind the same
kind of limit per address. On the management ports, which are not on
the public proxy, a limit per person works the same way, with a
function that reads the access token's `sub`
([Users and roles](#users-and-roles)).

A client over the limit gets 429 ([RFC 6585, 4](https://www.rfc-editor.org/rfc/rfc6585.html#section-4))
and should try later. If you limit your identity's public port, a
partner's Portitor connector that asks your credential service and
gets 429 answers its own caller 503, so that one tries later too
([Security](#security), "Caller authentication").

## After deployment

Running Portitor day to day is in [OPERATING](OPERATING.md): the
[health checks and probes](OPERATING.md#health-and-logs), the log lines
and what to do about them, [traces and metrics](OPERATING.md#traces-and-metrics),
[backup and restore](OPERATING.md#backup-and-restore),
[changing a key](OPERATING.md#rotating-a-key), and
[upgrades](OPERATING.md#upgrade-and-rollback) with the notes of every
release.

## Two data spaces

One connector serves one dataspace
([ADR 0024](adr/0024-several-data-spaces.md), accepted for 1.0). If
your organisation is in two dataspaces, run **one connector per
dataspace**. Each connector has its own:

- host name and `PORTITOR_PUBLIC_URL` (the connector serves
  `/dsp/2025-1` at the root of its host), and its own management port
  and key;
- database ([Database](#database));
- datasets file, with the description and the offers that dataspace
  asks for; the `portitor:source` of a dataset can be the same in both;
- `PORTITOR_TRUSTED_ISSUERS`, with the issuers of **that dataspace
  only**, and that dataspace's `PORTITOR_DCP_SCOPES`,
  `PORTITOR_POLICY_CREDENTIALS` and bundle settings.

A member of one dataspace is then refused by the connector of the
other, because its credential comes from an issuer that connector does
not trust.

For the identity there are two ways:

| | One identity and DID per dataspace (the default) | One shared identity and DID |
|---|---|---|
| Deploy | One `portitor-identity` per dataspace, each with its own DID, key, database and host name. Each connector uses the STS of its own identity | One `portitor-identity`. Both connectors have the same `PORTITOR_PARTICIPANT_ID`, `PORTITOR_STS_URL` and STS client secret |
| `PORTITOR_TRUSTED_ISSUERS` of the identity | That dataspace's issuers | The issuers of both dataspaces |
| Credentials | Each identity asks its dataspace's issuer. With Gaia-X, one onboarding per identity | The one identity asks each issuer |
| What partners learn | Nothing about the other dataspace | **A partner in one dataspace learns that you are a member of the other,** when both use the same credential type: it asks for `MembershipCredential` and gets both (DCP has no scope by issuer). Its own check skips the credential of the issuer it does not trust |

Use a shared DID only if this disclosure is acceptable in both
dataspaces. With a shared DID, also remember that a partner whose connector
trusts both issuers refuses you while one of the two credentials is
revoked or expired ([Security](#security), "Caller authentication").

Both ways were tested by hand on one machine
([TESTING](TESTING.md#two-data-spaces)). One connector for several
dataspaces is planned after 1.0.

## Users and roles

Portitor is system to system: partners are participants, not people
([ADR 0025](adr/0025-users-and-roles.md)). Inside your organisation,
since 1.7, each management API (connector, identity, issuer) takes an
OAuth 2.0 access token of **your own identity provider**, beside its
key ([ADR 0034](adr/0034-access-tokens-on-the-management-apis.md)). The
key is deprecated and removed in 2.0 ([STABILITY](STABILITY.md#stable-in-1x)).
People and applications sign in there and get the rights of their
role, and the audit line names them. Portitor never sees a password; it
checks the token's signature with the identity provider's public keys.

### Connect your identity provider

Set the three settings on each component whose API people use; all
three or none. They are read at start.

| Variable | Default | Meaning |
|---|---|---|
| `PORTITOR_OAUTH2_ISSUER` | none (tokens off) | The identity provider's issuer identifier. A token's `iss` must be exactly this text |
| `PORTITOR_OAUTH2_JWKS_URL` | none | The identity provider's JWK Set (its public keys). `https://` only, `http://` only with `PORTITOR_ALLOW_HTTP`. The block on internal addresses does not apply: it is your choice |
| `PORTITOR_OAUTH2_AUDIENCE` | none | This API's name in the token's `aud`. Give each component its own (`acme-connector`, `acme-identity`), so that a token for one is not taken by another |
| `PORTITOR_OAUTH2_JWKS_CACHE_SECONDS` | `300` | How long the keys are kept. A token signed with a key not in the copy reads the keys again, so a new key of the identity provider is seen at once. The keys are read at most once every 10 seconds; if a read fails, the keys read before are used |

The management API is on when the key file is set, the token settings
are set, or both. With tokens only, no key exists. If the keys were
never read and cannot be read, a call with a token gets HTTP 503 and
the log says `cannot read the identity provider's keys`; the key keeps
working.

### What a token must hold

The check follows RFC 9068, section 4
([ADR 0034](adr/0034-access-tokens-on-the-management-apis.md),
decision 2). A token that fails it gets HTTP 401 with
`WWW-Authenticate: Bearer` and one text for every case; the reason is
in the audit line.

| Part | Rule |
|---|---|
| Header `typ` | `at+jwt` or `application/at+jwt` ([RFC 9068, 2.1](https://www.rfc-editor.org/rfc/rfc9068.html#section-2.1)), or absent. `JWT` is refused: an ID token is not an access token |
| Header `alg` | `ES256`, `PS256` or `RS256`. `none` and the HMAC algorithms are never accepted |
| Header `crit` | Refused when present: Portitor understands no JWS extension ([RFC 7515, 4.1.11](https://www.rfc-editor.org/rfc/rfc7515.html#section-4.1.11)) |
| Header `kid` | A key of the JWK Set with that id: EC P-256 or RSA, `use` absent or `sig`. Other keys of the set are skipped |
| `iss` | Exactly `PORTITOR_OAUTH2_ISSUER` |
| `aud` | A string or a list that holds `PORTITOR_OAUTH2_AUDIENCE` (required) |
| `exp`, `nbf` | Not expired, valid already, with one minute of leeway |
| `sub` | Required: the audit line names the caller by `iss` and `sub` |
| `scope` | Values separated by spaces ([RFC 8693, 4.2](https://www.rfc-editor.org/rfc/rfc8693.html#section-4.2)); values outside the grammar below, such as `openid` or `profile`, are ignored. No `scope`: no rights |

`client_id`, `iat` and `jti`, which RFC 9068 also requires, are not
checked. Tokens bound to a key (DPoP, mTLS `cnf`) are checked as
bearer tokens: the binding is not checked. Opaque tokens (token
introspection) are not supported. An identity provider that writes
`scp` in place of `scope` (Microsoft Entra ID) needs a mapper, or its
tokens grant nothing.

### Scopes

Scopes follow Eclipse EDC's names,
`<api>[:<resource>]:read|write|admin`. `write` includes `read`;
`admin` is taken as `write`, because a Portitor component has one
participant.

| Component | `GET`, and the `POST`s that only read | Every other call | A transfer's `dataAddress` |
|---|---|---|---|
| connector | `management-api:read` | `management-api:write`, also for a catalog or dataset request with `additionalScopes` | also `management-api:edrs:read` |
| identity | `identity-api:read` | `identity-api:write` | |
| issuer | `issuer-admin-api:read` | `issuer-admin-api:write` | |

The `POST`s that only read are the connector's `POST
/v1/catalog/request` and `POST /v1/catalog/dataset/request`: they ask a
provider and change nothing here. With a non-empty `additionalScopes`
they need `management-api:write`: our identity component then lets the
provider read more of our credentials
([ADR 0034](adr/0034-access-tokens-on-the-management-apis.md), decision
5). A valid token without the scope gets HTTP 403; its `detail` names
the scope it needs (`the access token's scopes do not allow this call:
it needs management-api:write`).

The `dataAddress` of a transfer holds the token that pulls the data. A
caller without `management-api:edrs:read` gets the transfer without
it. That scope does not open the API on its own: a reader of transfers
needs `management-api:read` too. Give it only to the people and
applications that fetch data.

A typical split:

| Role | Scopes |
|---|---|
| operator | `management-api:write management-api:edrs:read identity-api:write issuer-admin-api:write` (the last one at the authority only) |
| reader (support, audit) | `management-api:read identity-api:read issuer-admin-api:read` |
| an application that fetches data | `management-api:write management-api:edrs:read` |

### The API key: break-glass

The key is deprecated and removed in 2.0 ([STABILITY](STABILITY.md#stable-in-1x)); while
it is set, each component logs a warning at start. Until then, the key
keeps every right, the `dataAddress` included. Keep it for the
scripts that already use it and for when the identity provider is down,
in your secret store, out of daily use. Every call with the key that
changes something is in the audit line as `actor: api-key`, so its use
can be watched. To run without a key, leave
`PORTITOR_MANAGEMENT_API_KEY_FILE` unset. Move each script to a client
of its own with the client credentials grant, and keep, for when no
person can sign in, a client with write scopes whose secret is in your
secret store ([ADR 0039](adr/0039-management-api-key-deprecated.md)).

### Audit lines

Each component writes one log line, target `portitor::audit`, message
`management call`, for every call that changes something, every refused
call, every read that returned a `dataAddress` and every catalog or
dataset request with `additionalScopes`. It goes to stdout
with the other log lines, in JSON, and is not exported to
OpenTelemetry. It never holds the key or the token. A reader's refused
write, from the hdab-intermediary scenario:

```json
{"timestamp":"2026-12-03T23:23:19.350592Z","level":"INFO","fields":{"message":"management call","component":"portitor-connector","method":"POST","route":"/v1/transfers","result":403,"actor":"token","issuer":"http://keycloak:8080/realms/hdab","subject":"ec789607-15e1-4c0e-bb70-51087d3155ee","dataAddress":false,"reason":"scope"},"target":"portitor::audit"}
```

The fields are listed in [STABILITY](STABILITY.md). `reason` is one
word: `no_credentials`, `not_the_key`, `malformed`, `type`, `issuer`,
`audience`, `expired`, `not_yet_valid`, `key`, `signature`,
`keys_unavailable` or `scope`; never a text the caller sent.
`processIds` is left out when the caller had no valid key or token.
`subject` is the
`sub` of the token: with Keycloak, the user's id, not the user name.
Keep the identity provider's own log to turn it into a person.

### Keycloak

The manual scenarios use Keycloak, version in
[ARCHITECTURE](ARCHITECTURE.md#specification-versions), with the realm
[examples/keycloak/realm.json](../examples/keycloak/realm.json) and
[scripts/keycloak-lib.sh](../scripts/keycloak-lib.sh)
([scenarios, "Users in Keycloak"](../scenarios/README.md#users-in-keycloak-17)).
What Keycloak sends, checked on that version on 2026-12-03 with real
tokens, in the Keycloak source of that tag and in its documentation:

| Claim or header | What Keycloak sends | What to set |
|---|---|---|
| `alg` | `RS256`: a new realm's default signature algorithm, with an RSA signing key in the JWK Set (seen on a new realm) | Nothing. The JWK Set also lists an `RSA-OAEP` key for encryption; Portitor skips it |
| `typ` (header) | `JWT` by default, which Portitor refuses | Client attribute `access.token.header.type.rfc9068` = `true` on every client that gets tokens for Portitor; the header is then `at+jwt` ([`USE_RFC9068_ACCESS_TOKEN_HEADER_TYPE`](https://github.com/keycloak/keycloak/blob/26.8.2/server-spi-private/src/main/java/org/keycloak/protocol/oidc/OIDCConfigAttributes.java)). The `typ: Bearer` in the payload is another claim, ignored |
| `iss` | `<base URL>/realms/<realm>`. Without a fixed hostname the base URL is the one the caller used, so the same realm has another `iss` on another address | Set the `hostname` option to the full public URL ([Keycloak, "Configuring the hostname"](https://www.keycloak.org/server/hostname)); `PORTITOR_OAUTH2_ISSUER` is then that URL with `/realms/<realm>` |
| `aud` | Only what mappers add: a string for one audience, a list for several | An audience mapper (type "Audience", `included.custom.audience` = the component's `PORTITOR_OAUTH2_AUDIENCE`) on the client scope of that component's scopes ([Keycloak, "Hardcoded audience"](https://www.keycloak.org/docs/latest/server_admin/index.html#_audience_hardcoded)) |
| `scope` | One string separated by spaces: the names of the client's client scopes that have "Include in token scope" on, and `openid` when the client asks for it ([Keycloak, "Include in token scope"](https://www.keycloak.org/docs/latest/server_admin/index.html#_client_scopes)) | One client scope per Portitor scope, named as above (`management-api:write`), as a default client scope of the clients |
| `sub` | The user's id; for a client credentials token, the id of the client's service account user | Keep the `basic` client scope, which adds it |
| `client_id` | Absent; `azp` names the client | Nothing: not checked |

Who gets which scope: give each client scope a role scope mapping
(`portitor-operator`, `portitor-reader`). Keycloak then adds the scope
to a token only when the user has one of its roles
([`isClientScopePermittedForUser`](https://github.com/keycloak/keycloak/blob/26.8.2/services/src/main/java/org/keycloak/services/util/DefaultClientSessionContext.java)),
so one client serves operators and readers alike.

The example realm has the clients `portitor-scripts` (client
credentials, with the operator's role), `portitor-console` (the
operator console's sign-in: authorization code flow with PKCE `S256`)
and `portitor-cli`. `portitor-cli` uses the password grant so that the
scenarios' scripts can sign in as a person; do not use it in
production: OAuth 2.1 does not specify the password grant
([draft-ietf-oauth-v2-1-17, section 1.8](https://datatracker.ietf.org/doc/html/draft-ietf-oauth-v2-1-17#section-1.8),
read on 2026-12-04). In production, run
Keycloak with `start`, TLS and a database, use your organisation's
existing realm if you have one, and add only the client scopes, roles
and clients above.

### What it does not change

- The provider's data plane does not know which person of the consumer
  pulls the data. The contract is between participants; the consumer
  answers for its people.
- Partners never see your tokens: DSP and DCP use the participant's
  own tokens (ADR 0016), not the person's.

## Console

The optional `portitor-console` image (since 1.7) gives your people web
pages for the three management APIs. They sign in at your identity
provider and act with their own access token and scopes. Why and how it
is built: [ADR 0035](adr/0035-operator-console.md); one request followed
step by step: [ARCHITECTURE](ARCHITECTURE.md#diagrams-c4-model), the
dynamic diagram "An operator signs in and starts a negotiation".

Start from [examples/console/compose.yaml](../examples/console/compose.yaml):
oauth2-proxy (the upstream image, not a Portitor one) in front of the
console. Set up [Users and roles](#users-and-roles) first; the console
adds no rights of its own.

| Variable | Default | Meaning |
|---|---|---|
| `PORTITOR_CONSOLE_TITLE` | `Portitor console` | Whose console this is, for example your organisation's name: shown in each page's header and window title (as `appTitle` in Eclipse EDC's DataDashboard). At most 80 letters, digits, spaces and `. , ( ) & _ -`; anything else stops the start. The header also names the identity provider the person signed in at (the token's `iss`) |
| `PORTITOR_CONSOLE_CONNECTOR_URL` | none | The connector's management API, `http(s)://host:port`, no path. Not set: the console has no connector page |
| `PORTITOR_CONSOLE_IDENTITY_URL` | none | The identity's management API, the same way |
| `PORTITOR_CONSOLE_ISSUER_URL` | none | The issuer's management API, for the dataspace authority |
| `PORTITOR_CONSOLE_CA_FILE` | the image's CA bundle | CA certificates (PEM) to check an `https://` address above |
| `PORTITOR_CONSOLE_RESOLVER` | the `nameserver` lines of the container's `/etc/resolv.conf` | DNS servers, separated by spaces, that resolve the host names above. nginx looks a name up again at most every 10 seconds, so a component that gets a new address is found. The default fits Docker and Podman networks and Kubernetes |

What to get right:

- **nginx is reachable from oauth2-proxy only.** It trusts the
  `X-Forwarded-Access-Token` header that oauth2-proxy adds. Publish no
  port of the console container; put it on a network that only
  oauth2-proxy and the management ports share.
- **One cookie secret for all replicas.** The session is in the
  encrypted cookie, so every oauth2-proxy replica needs the same
  `--cookie-secret-file` (32 random bytes) and the same client secret.
  No session store and no sticky sessions.
- **`--cookie-samesite=lax` when your identity provider is on another
  site** than the console (another registrable domain). With `strict`
  the browser does not send the session cookie on the first page after
  the login. The custom header `X-Portitor-Console` still stops calls
  from other sites.
- **The client.** Register oauth2-proxy at your identity provider as a
  confidential client with the authorization code flow, PKCE `S256` and
  the redirect URL `https://<console host>/oauth2/callback`. Its access
  tokens need the audiences and scopes of the APIs the console calls.
  In Keycloak, the example realm's client `portitor-console` does this
  ([Keycloak](#keycloak)); give each person the realm role
  `portitor-operator` (writes) or `portitor-reader` (reads only).
- **TLS** ends at your reverse proxy, in front of oauth2-proxy, as for
  the public ports ([Security](#security)).
- **Paths go on as sent.** nginx forwards the path after
  `/api/<component>` as the browser sent it, without decoding it, so an
  id with an encoded `/` (a credential id that is a URL) reaches the API
  whole. A path with a `.` or `..` segment, plain or encoded, gets 400.

**Finding a provider and negotiating** (the connector page, since 1.8):

- A catalog may list other participants, as a dataspace's registry does
  ([ADR 0042](adr/0042-dataspace-registry.md)). The page shows each one's
  DID and DSP address, and a button that reads its catalog from that
  participant itself.
- A negotiation goes to the address that the dataset's distributions name
  (`accessService`). Until 1.7 it went to the address the catalog came
  from. A Portitor provider names its `PORTITOR_PUBLIC_URL` plus
  `/dsp/2025-1`, so both are the same unless you read the catalog at another
  name of that provider, for example an internal one.
- The page shows the provider's DID and that address with each dataset, and
  warns when its host is not the one the catalog came from. **Check both
  before you negotiate**: a wrong address can lead to a server that reads
  along ([R-53](RISKS_AND_TECHNICAL_DEBTS.md#r-53)).
- A dataset whose distributions name no address has no button. You can still
  negotiate it with the management API (`POST /v1/negotiations`).

To try it on one machine: `CONSOLE=1 scenarios/data-permits/run.sh`
([the scenario, "The operator console"](../scenarios/data-permits/README.md#the-operator-console-17)).

## Known limits

In this version. See also [STABILITY](STABILITY.md#what-10-does-not-do)
for what 1.0 does not do (no TLS in the services, one connector per
dataspace, no persons, no test with Simpl-Open),
[SECURITY-ASSURANCE.md](SECURITY-ASSURANCE.md), and
[RISKS_AND_TECHNICAL_DEBTS.md](RISKS_AND_TECHNICAL_DEBTS.md) for every
known risk and technical debt, with its status and target release.

- **Admission.** Partners are admitted by one credential type
  (`MembershipCredential`, `PORTITOR_DCP_SCOPES`); offers may add
  credential claims (ADR 0019), compared as text only. Since 1.4 a
  dataset's access policy hides it from the members it does not hold
  for, in the catalog and at negotiation; the offers of a dataset that
  is shown are shown to all. Credential schemas are not
  checked: the issuer publishes each definition's `credentialSchema` URL
  and no component fetches it.
- **Revocation** takes up to `PORTITOR_STATUS_LIST_CACHE_SECONDS` to be
  seen ([Status list cache](#status-list-cache)); a running download up
  to 60 seconds more
  ([Revocation and running transfers](#revocation-and-running-transfers)).
- **Policies.** Only `dateTime`, `purpose` and credential claims are
  understood, any other term is refused, and prohibitions and duties are carried
  into agreements but not enforced ([Policies](#policies)).
- **Negotiations** start from the consumer only; a provider cannot start
  one with an offer ([TD-35](RISKS_AND_TECHNICAL_DEBTS.md#td-35)).
- **Transfers.** Pull, and since 1.1 push over HTTP into S3-compatible
  object storage; no other way to move data. A push token is the
  consumer's, and a push is sent whole, in one request, from the
  beginning each time. A data access token ends
  `PORTITOR_DATA_TOKEN_SECONDS` after the transfer starts and is not
  renewed; the consumer then asks for a new transfer. Only `GET` of the
  whole source; no credentials are sent to it. As provider, a transfer
  request repeated with the same `consumerPid` gets the transfer it
  already has ([TD-34](RISKS_AND_TECHNICAL_DEBTS.md#td-34)).
- **Transfers as consumer.** Each `POST /v1/transfers` starts a new
  transfer. Your own system fetches the data with the data address; the
  connector does not download it, except for a push, which it stores in
  your push bucket.
- **Reading a provider's catalog** (`POST /v1/catalog/request` and
  `/v1/catalog/dataset/request`, [Management API](#management-api)). At
  most 16 MiB of answer are read, a fixed limit with no setting; a
  larger catalog gets HTTP 502. The request is sent once and waits up
  to 30 seconds. Of a catalog sent in pages (DSP 2025-1, catalog HTTPS
  binding, "Pagination") only the first page is returned, with the
  provider's `Link` headers copied to the answer. No filter is sent:
  EDC's `querySpec` is refused with 400. A compressed answer
  (`Content-Encoding: gzip`, which the connector does not ask for) is
  not read and gets 502. A catalog without a `participantId`, or with
  one that differs from `counterPartyId`, gets 502
  ([TD-38](RISKS_AND_TECHNICAL_DEBTS.md#td-38),
  [TD-36](RISKS_AND_TECHNICAL_DEBTS.md#td-36)).
- **Datasets** come only from the datasets file or one URL that answers in
  the same form ([Datasets URL](#datasets-url)); other catalogue formats
  and APIs are not read. No API writes datasets or policies.
- **Bundle.** A file with a role this version does not know is skipped,
  so a rule of a later kind is not enforced until the connector is
  upgraded ([bundle](#schema-and-vocabulary-bundle)). The readiness
  check `bundle` does not show skipped files (it only passes or
  fails); the log, the gauge and the job log do.
- **SHACL.** Only the subset `portitor-shacl` implements (ADR 0005).
  Shapes that use anything else are refused when the bundle is loaded;
  `sh:extends` and `sh:shape` are ignored with a warning.
- **Gaia-X.** Tested against a local Gaia-X compliance service in test
  mode (gx-compliance v2.16.0), not the Gaia-X Lab or a production
  clearing house. You get the registration number credential from a
  notary yourself; label levels 1 to 3, service offering credentials and
  OpenID4VC are not supported. The identity signs the legal person
  credential itself; another signer cannot be named. A Gaia-X compliance
  credential is checked between Portitor connectors only; EDC does not
  accept it (ADR 0022).
- **Scale.** Several replicas need PostgreSQL; a SQLite file serves one
  process ([Database](#database)). A database call blocks its thread
  until it answers ([TD-40](RISKS_AND_TECHNICAL_DEBTS.md#td-40)).
  STS tokens are not cached: each DSP request costs one STS call, and
  each incoming one a presentation query. On SQLite, every request
  waits for its database write to reach the disk, one write at a time
  per file; measured for 0.12, new negotiations did not slow 100 pulls in
  flight beyond the agreed limit
  ([BENCHMARKS](BENCHMARKS.md#td-40-do-negotiations-slow-the-data-plane-down),
  [TD-40](RISKS_AND_TECHNICAL_DEBTS.md#td-40)). Each pull in flight uses
  memory in the connector and two connections (one from the consumer,
  one to your data source); see [BENCHMARKS](BENCHMARKS.md#data-plane)
  before you plan for hundreds of pulls at once, and raise the open
  files limit (`ulimit -n`) above twice that number.
- **Network.** Internal callback, push and provider
  addresses are refused only with the [block](#internal-addresses) on, which
  is off by default in 1.x ([Security](#security), "Outbound calls").
- **Panics.** A panic (a bug) does not stop the process: the request
  gets HTTP 500 and a background task starts again
  ([OPERATING](OPERATING.md#health-and-logs), the `panic` lines). Alert
  on `portitor.http.request.panicked` and `portitor.task.panicked`.
  Still run each container with a restart policy: a failed start, a
  stopped management server and a kill for lack of memory end the
  process ([SECURITY-ASSURANCE](SECURITY-ASSURANCE.md#what-a-panic-does),
  [TD-41](RISKS_AND_TECHNICAL_DEBTS.md#td-41)).
