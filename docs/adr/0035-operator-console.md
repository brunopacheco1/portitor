<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0035: Operator console

- Status: **Accepted** (2026-12-04, by the maintainer; proposed on
  2026-12-03).
- Date: 2026-12-03
- Scope: release 1.7
  ([ROADMAP](../ROADMAP.md#17-users-and-the-data-plane)). Builds on
  [ADR 0034](0034-access-tokens-on-the-management-apis.md) (access
  tokens on the management APIs). Takes the scope of the withdrawn draft
  ADR 0030 (a demo console in plain HTML and JavaScript), but not its
  key handling. Decisions D7, D8, D9, D10 and D11 of the 1.7 plan are
  the maintainer's (2026-12-03).

## Context

A person who runs Portitor reads and acts through three management APIs
(connector, identity, issuer). Until 1.6 that meant curl, the Bruno
collection in `_http/` or a scenario script, each with the API key,
which grants every right. Since 1.7 each API also takes an access token
of the participant's own identity provider, with scopes
(ADR 0034). What is missing is a page in a browser where each person
signs in, sees what the APIs show, and acts with their own token and
scopes.

The withdrawn ADR 0030 draft (2026-11-28) proposed a demo console: a
folder of HTML and JavaScript, served by nginx, with nginx adding the API
key of each component. It was withdrawn because an operator tool must
not act with the key: whoever reaches the page has every right, and the
audit line ([STABILITY, Audit line](../STABILITY.md#audit-line)) cannot
say who acted.

Architecture principles that apply: few components, and a new one needs
an ADR (3); secure by default, non-root and read-only containers (7);
configuration through the environment (10); several replicas, no state
in one process (14).

## What the sources say (checked 2026-12-03)

| Source | What it says |
|---|---|
| [RFC 10017](https://www.rfc-editor.org/rfc/rfc10017.txt) (BCP 212, August 2026), 6 | Three patterns for a browser application, "in decreasing order of security": Backend for Frontend (BFF), token-mediating backend, browser-based OAuth client |
| RFC 10017, 6.1 | The BFF is a confidential client; it keeps the tokens in a cookie-based session, "avoiding the direct exposure of any tokens to the browser-based application"; it forwards every request to the resource server and adds the access token |
| RFC 10017, 6.1.1 | The BFF "removes the cookie from the request, attaches the user's access token to the request, and forwards it" |
| RFC 10017, 6.1.2.1 | A "check session" endpoint may also return "identity information about the authenticated user" |
| RFC 10017, 6.1.2.3 | A client-side session (all session data in a signed, optionally encrypted cookie) needs no server state; with a BFF, revoking the tokens is enough to end access |
| RFC 10017, 6.1.3.1 | The BFF MUST be a confidential client and MUST use the authorization code grant |
| RFC 10017, 6.1.3.2 | Cookies: `Secure` and `HttpOnly` MUST; `SameSite=Strict`, path `/`, no `Domain` and a `__Host-` name prefix SHOULD; a cookie that holds tokens SHOULD be encrypted |
| RFC 10017, 6.1.3.3 | The BFF MUST defend against CSRF. A bodiless `POST` needs no CORS preflight, so the BFF SHOULD require a custom request header on every call |
| RFC 10017, 6.1.3.6 | The BFF MUST forward only to an allow-list of resource servers and paths; limiting the methods per path reduces the attack surface further |
| [oauth2-proxy v7.15.6](https://github.com/oauth2-proxy/oauth2-proxy/releases/tag/v7.15.6) (2026-11-05), "Session Storage" | Cookie storage is the default: "all session information is stored in client side cookies", the proxy "is completely stateless", and the `cookie-secret` encrypts the data in the cookie. Concurrent refreshes "can be conflicts which force users to re-authenticate" |
| oauth2-proxy v7.15.6, "Overview" | `--code-challenge-method` (`S256` recommended); `--cookie-refresh` refreshes the session with the refresh token, Keycloak included; `--cookie-secret-file` (16, 24 or 32 raw bytes); `--cookie-secure` (default true), `--cookie-httponly` (default true), `--cookie-samesite`, `--cookie-name` (a `__Host-` prefix advised); `--pass-access-token` passes the access token "to upstream via X-Forwarded-Access-Token header"; `--pass-authorization-header` passes the **ID token**, not the access token; `--skip-auth-strip-headers` (default true) removes such headers when a client sends them |
| oauth2-proxy v7.15.6, "Endpoints" | `/oauth2/sign_in`, `/oauth2/sign_out`, `/oauth2/start`, `/oauth2/callback`, `/oauth2/userinfo` ("the user's email from the session"), `/oauth2/auth`, `/ping`, `/ready`. No endpoint returns the access token's scopes |
| oauth2-proxy v7.15.6, "Keycloak OIDC" | `--provider=keycloak-oidc`; the client needs an audience mapper with its own client id in `aud`, "Add to access token" on |

The image tags, digests and versions used are in
[ARCHITECTURE, "Specification versions"](../ARCHITECTURE.md#specification-versions).

## Options

### Where the token lives (D7)

| Option | For | Against |
|---|---|---|
| A. Browser-based OAuth client: the page signs in with PKCE and holds the token | No server part | The least secure pattern of RFC 10017; any script in the page can take the token |
| B. Token-mediating backend: a server signs in and hands the token to the page | Small server | The token is still in the browser (RFC 10017, 6.2) |
| **C. Backend for Frontend: oauth2-proxy signs in and keeps the token in an encrypted cookie; nginx serves the page and forwards the API calls** | The pattern RFC 10017 ranks most secure; both are maintained images; no Portitor code holds a token; stateless | Two containers next to the console files; a second web server to configure |
| D. A BFF written in Rust, in a Portitor binary | One process | A session store, cookie crypto and an OAuth client to write and audit; against "small, simple components" |

### How the page is built (D8)

| Option | For | Against |
|---|---|---|
| **Plain HTML, CSS and JavaScript modules, no npm and no build step** | Nothing to install; REUSE covers every file; no second dependency tree beside cargo-vet; the maintainer can read it | No components or types; more code by hand |
| A framework (React, Angular, Vue) with a build step | Faster to write | A second toolchain and an npm tree to audit, for a tool the maintainer must read |
| EDC's DataDashboard, adapted | Exists | It speaks EDC's Management API v3; an Angular fork |

### How it ships (D11)

| Option | For | Against |
|---|---|---|
| A folder only; the operator serves it | No new image | Every operator writes the nginx configuration that this ADR's security rests on |
| **A fourth image, `portitor-console`: pinned nginx with the files and the configuration, built, signed and attested like the other three** | One tested configuration; the same supply chain checks as the other images | A new component (principle 3: this ADR); an nginx base image to keep current |
| The console inside each binary, on the management port | No new image | A web stack in each binary; against "small, simple components" |

## Decision

1. **Backend for Frontend (RFC 10017, 6.1) with oauth2-proxy and
   nginx (D7).** The browser talks only to oauth2-proxy. oauth2-proxy is
   the confidential client of the participant's identity provider
   (authorization code grant with PKCE `S256`), keeps the session in its
   encrypted cookie and forwards every request to the console's nginx
   with the access token in `X-Forwarded-Access-Token`
   (`--pass-access-token`). nginx moves that value into
   `Authorization: Bearer` for the management API, and drops the cookie,
   the custom header, `X-Forwarded-Access-Token` and the user headers
   (`X-Forwarded-User`, `-Email`, `-Groups`, `-Preferred-Username`). oauth2-proxy is
   not a Portitor image: the operator runs the upstream image, pinned by
   digest; Portitor gives a worked example
   ([examples/console/compose.yaml](../../examples/console/compose.yaml)).
2. **nginx holds no key and no token.** It has no API key, and it keeps
   no token between requests: each request brings its own. The
   management APIs check every token (ADR 0034); a scope the person
   lacks gives 403, whatever the page shows.
3. **Settings of the oauth2-proxy example**, from RFC 10017 6.1.3:
   `--provider=oidc` (oauth2-proxy's Keycloak OIDC page asks for the
   console's client id in the access token's `aud` too, which the
   management APIs do not need), `--code-challenge-method=S256`,
   `--session-store-type=cookie`, `--cookie-secret-file`,
   `--cookie-name=__Host-portitor-console`, `--cookie-secure=true`,
   `--cookie-httponly=true`, `--cookie-samesite=strict` with
   `--cookie-csrf-samesite=lax` (the login's own CSRF cookie must come
   back from the identity provider's redirect), no `--cookie-domain`,
   `--cookie-refresh` shorter than the access token's lifetime,
   `--pass-access-token=true`, `--pass-authorization-header=false`
   (it would pass the ID token), `--pass-basic-auth=false`,
   `--api-route` for `/api/` and `/console/session` (401 instead of a
   redirect to the login, so the page can say so), and one upstream, the
   console's nginx. When the identity provider is on
   another site than the console, a `Strict` session cookie is not sent
   on the first page after the login; the operator then sets `lax`, and
   the custom header of point 5 still stops cross-site calls.
4. **Strict allow-list in nginx** (RFC 10017, 6.1.3.6). Each component
   has a fixed prefix, `/api/connector/v1/`, `/api/identity/v1/` and
   `/api/issuer/v1/`, forwarded to that component's management address
   and to `/v1/` only, with the methods `GET`, `POST`, `PUT` and
   `DELETE`. The addresses are settings of the image
   (`PORTITOR_CONSOLE_CONNECTOR_URL`, `PORTITOR_CONSOLE_IDENTITY_URL`,
   `PORTITOR_CONSOLE_ISSUER_URL`); a component not set has no prefix and
   its page says so. Anything else is a static file or 404. The path
   after the prefix goes on as the browser sent it, not decoded or
   normalised, so an encoded id reaches the API whole; a `.` or `..`
   segment, plain or encoded, is refused with 400.
5. **CSRF** (RFC 10017, 6.1.3.3): nginx refuses with 403 an API call
   without the header `X-Portitor-Console: 1`, which the page sends on
   every call. With the `SameSite` cookie and a page on the same origin
   as the API prefix, a cross-site page cannot make a call that carries
   both.
6. **What the page shows of the token.** No oauth2-proxy endpoint gives
   the scopes. nginx answers `GET /console/session` with the middle
   part of the access token, the claims, without the signature, so the
   page can read `sub`, `preferred_username`, `exp` and `scope` and
   show a button only when the scopes allow it (D9). Without the
   signature the value is not a token: it cannot be sent to an API.
   When the access token is not a JWT, the page gets no claims, shows
   every button, and shows each 403 with its reason. Either way the
   button is a convenience: the API decides.
7. **What the console does (D9):** only calls the management APIs
   already have, with the field names of the OpenAPI files in
   [docs/api/](../api/):
   - identity: credentials with their status, credential requests,
     offers; ask for a credential; delete a credential;
   - issuer: participants and their claims, register one, replace its
     claims, issued credentials, revoke one;
   - connector: a provider's catalog, start a negotiation from an
     offer, negotiations, start a transfer from an agreement, transfers
     as consumer and as provider, suspend, start, complete and end
     them; the data address only when the API returned it
     (`management-api:edrs:read`, ADR 0034, decision 6); harvest jobs
     and their refused entries. Since 1.8 also the participants that a
     catalog lists, and the negotiation goes to the address the dataset
     names ([ADR 0042](0042-dataspace-registry.md), "How a consumer
     negotiates").
   A refused call (401, 403, 4xx, 5xx) shows the `detail` of the
   problem answer.
8. **No route to list the connector's datasets (D10).** The provider
   page shows the harvest jobs: counts and each refused entry with its
   reason. The connector is not a catalogue
   ([spike](../spikes/1.7-where-data-users-find-datasets.md), option B).
9. **Plain files (D8).** `console/` holds HTML, one CSS file and small
   JavaScript modules, with no npm and no build step, no external
   script, font or style. nginx sends a strict Content Security Policy
   (`default-src 'none'`, scripts, styles and calls from the page's own
   origin only, no inline script or style, `frame-ancestors 'none'`).
   The page writes text with `textContent`, never `innerHTML`.
10. **A fourth image, `portitor-console` (D11).** A target in the
    `Dockerfile` on `nginxinc/nginx-unprivileged`, pinned by digest and
    updated by Dependabot: user 101, not root; it runs with a read-only
    root file system (its configuration is written to `/tmp` at start);
    a health check on `GET /console-health`. The release workflow
    builds, signs (cosign), attests (SLSA provenance and a CycloneDX
    SBOM) and rebuilds it like the other three. Its SBOM names the base
    image and the console files; it does not list the packages inside
    the base image.
11. **Several replicas** (principle 14, [ADR 0029](0029-several-replicas.md)).
    The session is in the cookie, so any oauth2-proxy replica serves
    any request when they share the cookie secret and the client
    secret. nginx keeps nothing. No sticky sessions, no session store.
    A refresh that two replicas run at once for one person may sign
    that person out (oauth2-proxy, "Session Storage"); it changes no
    answer of an API.

## Consequences

- A person acts with their own token; the audit line names them
  (`issuer`, `subject`), and their scopes limit what they can do.
- A fourth image to build, sign and keep current: the nginx base image
  joins Dependabot's Docker updates. The C2 diagram, the release notes
  and the checks that list the images gain one entry.
- oauth2-proxy and the identity provider are the operator's to run;
  the example pins oauth2-proxy by digest.
- The console must follow the management APIs when a route is added;
  the frozen interface makes a change rare.
- Plain JavaScript is a second language in the repository, kept small,
  with comments where a pattern hides the intent.

## Not verified

- Strict `SameSite` with an identity provider on another site: the
  manual scenario runs both on `localhost`, which is one site.
- Identity providers other than Keycloak with oauth2-proxy.
