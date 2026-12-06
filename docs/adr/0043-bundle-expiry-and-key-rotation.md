<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0043: Bundle expiry and bundle key rotation

- Status: **Proposed** (2026-12-06)
- Date: 2026-12-06
- Scope: release 1.8. Amends
  [ADR 0005](0005-schema-and-vocabulary-registry.md); answers the bundle
  part of [TD-16](../RISKS_AND_TECHNICAL_DEBTS.md#td-16) and closes
  [R-22](../RISKS_AND_TECHNICAL_DEBTS.md#r-22).

## Context

R-22: `latest.json` is not signed, so someone on the path can hold back
a newer bundle; and a connector that cannot reach the authority keeps
using its cached bundle with the key it stored
(`crates/portitor-bundle/src/store.rs`, `.bundle-key.json`), so a
bundle key revoked meanwhile is not noticed. The bundle has no expiry
and no documented way to change its key.

Two constraints:

- The manifest is frozen for 1.x: its JSON Schema has
  `additionalProperties: false` at the top
  ([bundle-manifest.schema.json](../schemas/bundle-manifest.schema.json)),
  so a 1.x connector refuses a manifest with a new field such as
  `expires`. The one opening is a file role it does not know (ADR 0005,
  amendment for 0.13).
- The JWS `kid` must be `<authority>#bundle-key` (ADR 0005), and 1.x
  connectors refuse any other.

## What others do (read 2026-12-05)

[TUF](https://theupdateframework.github.io/specification/latest/)
gives every metadata file an `expires` time; a client "MUST NOT trust
an expired file" and reports a freeze attack. A short-lived
**timestamp** file, signed online, names the current snapshot by its
hash; that stops a replay or a held-back update. Root keys rotate
through a new root file signed by both the old and the new keys.
Sigstore's public TUF repository renews its timestamp about weekly.

## Decision (proposed)

1. **A signed pointer beside `latest.json`: `latest.jws`.** A compact
   JWS (ES256, `kid` `<authority>#bundle-key`) whose payload names the
   version, the SHA-256 of its `manifest.json`, when the pointer was
   signed (`issued`) and when it expires (`expires`). This is TUF's
   timestamp role. `latest.json` stays, unchanged, for 1.x connectors
   that do not know `latest.jws`; it and `latest.jws` name the same
   version. The manifest does not change.
2. **Expiry is for the pointer, not the bundle.** A version's rules do
   not go bad with time; what goes bad is the connector's knowledge
   that it has the newest one. The authority signs a new pointer before
   the old one expires (default 7 days; `portitor-issuer bundle
   renew`, or the issuer itself when it holds the bundle key in
   OpenBao, ADR 0033).
3. **A connector that follows `latest`** reads `latest.jws` when the
   authority serves it and then requires it: once it has seen one, it
   never goes back to `latest.json` alone (no downgrade). It checks the
   signature against the authority's DID document, the manifest
   digest, and that `issued` is not before the pointer it last took.
4. **When the pointer has expired** (the authority cannot be reached,
   or serves an old one): the connector keeps the version in use and
   keeps serving; the health check reports the bundle as stale, a
   metric counts it, and each bundle run says so. It does not stop: the
   authority being down must not stop the dataspace (maintainer,
   2026-12-06). No setting to refuse while stale.
5. **Key rotation, with the same `kid`.** The authority puts the new key
   in its DID document under `#bundle-key` and, at the same time,
   publishes a new bundle version and pointer signed with it. A
   connector that reads the new DID document verifies the new version
   with the new key; one that still sees the old pointer refuses it and
   keeps the version in use until the next run. Old versions are not
   signed again. DEPLOYING gets the steps.

   Today the version in use is never checked again against the
   authority's current key (read 2026-12-06): a periodic check that
   finds `latest.json` naming the version in use stops there, and a
   start loads the kept copy with the kept key
   (`check` and `kept_or_fetched` in
   `crates/portitor-connector/src/bundle_harvest.rs`; `load` in
   `crates/portitor-bundle/src/store.rs`). After a leaked key, a
   version signed with it stays in use; and if it claims an `issued`
   far in the future, the no-rollback rule refuses every honest version
   after it. So, new in 1.8: at each check, when the DID document's
   bundle key is not the kept key of the version in use, the connector
   verifies that version again with the current key. If it fails, the
   version is no longer trusted: the connector takes the version the
   signed pointer names, whatever its `issued`, and the run says so.
6. **What this does for R-22.** A held-back newer bundle is seen at the
   latest when the pointer expires. A key revoked while a connector is
   offline is seen as a stale bundle within the expiry time. R-22
   closes, with that window written in the risk.
7. **A fixed version** (`PORTITOR_BUNDLE_VERSION` set to a version)
   does not read the pointer and never goes stale: the operator chose
   it.

## Options not taken

- **`expires` in the manifest.** Breaks every 1.x connector (frozen
  schema).
- **A second `kid` during rotation.** 1.x connectors refuse it.
- **Refuse everything when expired.** Turns an authority outage into a
  dataspace outage.

## Consequences

- New: `latest.jws`, the renew command, a health check state and a
  metric (in `telemetry/metrics.rs`, fixed attributes only). Each gets
  its line in [STABILITY](../STABILITY.md).
- [TD-01](../RISKS_AND_TECHNICAL_DEBTS.md#td-01) stays open: this is
  still Portitor's own format. It follows TUF's roles without taking
  TUF itself; adopting TUF as a whole is a 2.0 question.

## Not verified

- How often the authority's DID document is read during a check
  (the did:web cache in `portitor-runtime`); it bounds how fast a
  rotation is seen.
