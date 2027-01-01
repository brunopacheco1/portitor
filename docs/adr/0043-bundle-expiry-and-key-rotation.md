<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0043: Bundle expiry and bundle key rotation

- Status: **Accepted** (2026-12-22, by the maintainer, with the changes
  of a review; proposed on 2026-12-06; decisions 12 to 14 and the notes
  before building added on 2027-01-01). Built in 1.8, and rehearsed with the
  real programs on 2027-01-01 (`scripts/rehearse-bundle-keys.sh`)
- Date: 2026-12-06
- Scope: release 1.8. Amends
  [ADR 0005](0005-schema-and-vocabulary-registry.md) and
  [ADR 0033](0033-key-custody-with-openbao.md) ("The bundle key", one
  version); answers the bundle part of [TD-16](../RISKS_AND_TECHNICAL_DEBTS.md#td-16) and closes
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
hash; that stops a replay or a held-back update. The timestamp has its
own key, so the key that signs content can stay offline. When the
timestamp key changes, a client forgets the last timestamp: otherwise
one signed far in the future would block every honest one after it (a
"fast-forward attack"). Sigstore's public TUF repository signs a
timestamp that is valid for 7 days, and renews it well before that (read
2026-12-22).

## Today's gap (read in the code 2026-12-06 and 2026-12-22)

A periodic check that finds `latest.json` naming the version in use
stops there (`check` in
`crates/portitor-connector/src/bundle_harvest.rs`). A start does check
the version against the authority's current key, but when that fails it
logs an error and goes on with the kept copy and the kept key. So after
a leaked key, a version signed with it stays in use; and if it claims an
`issued` far in the future, the no-rollback rule refuses every honest
version after it. The attacker needs the leaked key and control of what
`PORTITOR_BUNDLE_URL` serves. The cure today: set
`PORTITOR_BUNDLE_VERSION` to a good version and restart, then go back to
`latest`.

## Decision

### The pointer

1. **A signed pointer beside `latest.json`: `latest.jws`.** A compact
   JWS (ES256, `typ` `portitor-bundle-pointer+jws`) whose payload names
   the version, the SHA-256 of its `manifest.json`, when the pointer was
   signed (`issued`) and when it expires (`expires`). This is TUF's
   timestamp role. `latest.json` stays, for 1.x connectors that do not
   know `latest.jws`; both name the same version. The manifest does not
   change. The payload gets a JSON Schema, a size limit and a fuzz
   target, as the manifest has.
2. **Its own key** (maintainer, 2026-12-22), listed in the authority's
   DID document as `<authority>#bundle-pointer-key`. It may be online,
   because it signs only pointers: whoever steals it can hold back a new
   version, but cannot make a bundle. The bundle key stays offline and
   signs only manifests (ADRs 0005 and 0033). The issuer refuses to start
   when the pointer key equals another key it lists.

   The key is listed under `verificationMethod` **only**, never under
   `assertionMethod` or another relationship. The authority's DID also
   signs credentials, and verifiers accept any `assertionMethod` key of
   the issuer: an online key there could sign membership credentials. The
   connector finds the key by its exact id and refuses it if it has a
   relationship; an issuer test checks the document. EDC checks the
   relationship from 1.0.0-RC9; RC8 and earlier accept any listed key.
   In a dataspace with such members the pointer key must stay offline,
   and DEPLOYING says so.
3. **The authority chooses to use it, and may stop.** A connector
   requires `latest.jws` exactly when the authority's DID document lists
   the pointer key. So a host that hides `latest.jws` is noticed at the
   first contact. An authority that stops takes the setting away, and so
   the key out of its DID document; the connector then follows
   `latest.json` as today, and says so in a warning.

   A fault must never look like that. So the issuer reads the pointer's
   public key at start from a file only (the JWK that `bundle renew`
   prints), also when the private key is in OpenBao, and does not start
   when it cannot read it. To change the key: make a new one, sign a new
   `latest.jws` with it, then change the JWK file and `latest.jws` in one
   restart. A connector that still has the old DID document reports stale
   until its first check after that copy has expired.
4. **How long it is valid** (maintainer, 2026-12-22): the authority
   decides, up to 90 days. DEPLOYING recommends 7 days, renewed daily by
   a scheduled job, with an online key; 30 to 90 days with an offline
   key. `portitor-issuer bundle renew` writes the pointer, with the key
   from a PEM file or OpenBao. The running issuer signs nothing, as
   today; it serves the file (a new route, not cached).
5. **What a connector checks**, when it follows `latest`: the signature
   with the pointer key of the DID document; `expires` at most 90 days
   after `issued`; `issued` not in the future; the manifest's digest;
   and that `issued` is not before that of the last pointer it took.
   Clocks may differ by 60 seconds. The last pointer's `issued`,
   `expires`, digest and key thumbprint are kept in the connector's
   database, beside the version in use, so every replica has the same
   (ARCHITECTURE principle 14). When the key's thumbprint changes, the last
   pointer's `issued` is not compared any more, and the first pointer that
   verifies with the new key replaces it.
6. **An expired pointer makes the bundle stale, never refused.** The
   authority being down must not stop the dataspace (maintainer,
   2026-12-06). There is no setting to refuse while stale.

   | Case | What the connector does |
   | --- | --- |
   | A version is in use; the pointer is expired, missing, or cannot be read | Keeps the version, does not take a new one, reports stale |
   | The DID document cannot be read | Keeps the version, takes no new one. With a pointer in the database: reports stale once its `expires` has passed, also after a restart. Without one: reports only that the authority cannot be reached |
   | No version yet; the pointer is expired | Takes the version it names, which is still checked with the bundle key, and starts with an error in the log |
   | No version yet; no pointer, though the DID document lists its key | The start stops, as today when the authority cannot be reached |
   | The pointer names the version in use with another digest | Refuses it, with an error: a published version never changes |

   Stale is reported by a warning, a gauge and the bundle run, **not**
   by the health check. That answer can only say healthy or not, and
   "not" would take every connector out of service at once.
   `PORTITOR_BUNDLE_REFRESH_SECONDS` of `0`, or longer than the
   pointer's life, gives a warning when the pointer is read: such a
   connector goes stale although nothing is wrong.
7. **A fixed version** (`PORTITOR_BUNDLE_VERSION` set to a version) does
   not read the pointer and never goes stale: the operator chose it. It
   is read at start only, as today, so decision 10 applies to it then.

### Rotating the bundle key

8. **Same `kid`, and the supported versions are signed again**
   (maintainer, 2026-12-22). 1.x connectors accept only
   `<authority>#bundle-key`. A new command,
   `portitor-issuer bundle sign`, writes a new `manifest.jws` for a
   version that exists; `manifest.json` and every digest stay the same.
   Without this, a connector with a fixed version would not start again
   after the rotation, because its signature no longer matches. The
   authority's steps:
   1. sign every version it still supports with the new key, in a copy
      of the bundles folder;
   2. switch the issuer to that folder and the new key, in one restart.

   A connector may see the old key for as long as it caches DID
   documents (`PORTITOR_DID_CACHE_SECONDS`, 5 minutes by default). In
   that time a running connector keeps what it has. One that starts
   reads the DID document anew; it fails only if the DID document and the
   bundles are not switched together (another host, or a cache in front).
9. **In OpenBao** the new bundle key is a **new transit key** with its
   own name (for example `portitor-bundle-2`), not a new version of the
   old one. The steps are those of decision 8: sign with
   `bundle sign --openbao-key portitor-bundle-2`, give the issuer's token
   `read` on the new key, then change `PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY`
   and the folder in one restart. The one-version rule of ADR 0033 does
   not change, and `bundle sign` refuses two live versions as
   `bundle build` does. (With two live versions the issuer leaves the key
   out of its DID document and cannot restart.) A connector takes a
   missing bundle key as "cannot tell" and keeps its bundle, never as
   "revoked".
10. **The version in use is checked against the current key**, at each
    check and at each start. The database also records the thumbprint of
    the bundle key that the version in use was verified with. When the
    DID document's bundle key is another one, the connector reads that
    version's `manifest.jws` again:
    - it verifies with the new key, over the manifest the connector
      keeps: the connector keeps the version and stores the new signature
      and key;
    - it does not verify: the version is **not trusted** any more. The
      connector goes on checking with its rules, because no rules would
      be worse, and reports it as it reports stale. It takes the next
      version that verifies with the current key. In the database it
      replaces the version only if that is still the distrusted one
      (compare-and-swap);
    - it cannot be read: the connector tries again at the next check.

    **The no-rollback rule still holds.** It has two exceptions, both only
    while the version in use is not trusted: a valid, unexpired pointer
    names the version, or the distrusted version's own `issued` is in the
    future. Otherwise whoever controls the bundle URL
    could serve an old signature during a rotation, and so move
    connectors back to an older version. So after a **leaked** key the
    authority publishes a new version, under a new name and issued after
    the leak: a connector never replaces a version by another one of the
    same name.

    A new container without a copy of a distrusted version takes, by the
    same rules, the version that verifies with the current key; if there
    is none, it stops and says why. A database row from before 1.8 has no
    thumbprint: that version is distrusted only when it can be read and
    does not verify.
11. **No version from the future.** A new version whose manifest has an
    `issued` more than 60 seconds ahead is refused. So a leaked key, or
    an authority with a wrong clock, cannot block later versions.

### Added before building (maintainer, 2027-01-01)

12. **A version the authority no longer has is not trusted,** when the
    bundle key has changed. Decision 10 says "it cannot be read: the
    connector tries again". A clear "not there" from the authority's host
    (HTTP 404 or 410) is now the second outcome, "it does not verify":
    otherwise a version signed with a leaked key, which the authority
    never had, would block honest versions for good. No answer, a time-out
    or a 5xx still means: try again. While the key has not changed, a 404
    changes nothing.
13. **A fixed version that the current key does not verify** starts, with
    an error in the log and the "not trusted" gauge, when it is the
    version recorded in the database and the container has a copy of its
    own (decisions 7 and 10). In every other case the start stops, as
    today; that is what decision 8 means.
14. **Names,** frozen with 1.8: the setting
    `PORTITOR_ISSUER_BUNDLE_POINTER_KEY_FILE` (a public JWK only), the
    route `GET /bundles/latest.jws`, and the commands

    ```text
    portitor-issuer bundle renew --bundles <folder> --valid-days <1 to 90>
        (--key <pem file> | --openbao-key <transit key name>)
    portitor-issuer bundle sign --bundles <folder> --version <version>
        --old-key <public key file>
        (--key <pem file> | --openbao-key <transit key name>)
    ```

### Notes before building (2027-01-01)

A reading of the code against this ADR left these cases open. They follow
from the decisions above.

- **The authority's DID document is read anew for each check** and each
  start, once, and used for the pointer key, the bundle key and the new
  version. With a copy kept for `PORTITOR_DID_CACHE_SECONDS`, a replica
  that still sees the old key would undo what another one did with the
  new key. So the 65 minutes below, and the cache times in decisions 3
  and 8, are upper limits.
- **The pointer key has three states:** not listed, refused, usable
  (`portitor_dcp::bundle::pointer_key_from_document`). Only "not listed"
  means that the authority uses no pointer. A key with a relationship,
  listed twice, with its id under another DID, or listed a second time
  under another id (in `verificationMethod`, `assertionMethod`,
  `authentication` or `capabilityInvocation`) is refused: a pointer is
  required and cannot be checked.
- **Any other fault of a pointer** (signature, form, signed in the future)
  counts as "cannot be read" in the table of decision 6. One signed before
  the last one taken is not taken; the bundle is stale only when the last
  one expires, as replicas may read two pointers in the other order. A
  good pointer whose version cannot be taken is a failed run, not a stale
  bundle.
- **"No version yet"** means none in the database. A new container with an
  empty cache is not that case.
- **Between checks** each process works out "stale" from the database and
  its clock.
- **The recorded pointer is forgotten** when a DID document that was read
  does not list the pointer key. When the key changed, it is replaced by
  the first pointer that verifies with the new one.
- **The database also records the SHA-256 of the version's
  `manifest.json`,** and whether the version is trusted. Another manifest
  under the same version is refused, on every path. The mark goes away
  when the signature verifies with the current key, or another version is
  taken. Trust comes from the database only, never from the key a
  container kept with its copy.
- **A 404 (decision 12) needs an issuer that means it.** From 1.8 the
  issuer answers 404 only for a file that does not exist or is not listed,
  and 5xx when it cannot read one or the bundles folder is not there; before, it answered 404 for both. With
  an older issuer a wrong mark goes away at the next check that reads a
  good signature. For a database row from before 1.8, which has no
  thumbprint, a 404 changes nothing: the connector cannot know whether the
  key changed. The cure there stays `PORTITOR_BUNDLE_VERSION`.
- **Decision 11 is for a new version found by following `latest`.** A
  fixed version is the operator's choice; the recorded version stays.
- **The payload of the pointer may get new fields later,** and a reader
  ignores those it does not know. The manifest cannot, and that is why
  the expiry could not go there.
- **`latest.json` is the one place where the authority chooses the
  version.** `bundle renew` reads it, checks that version and signs the
  pointer to it. `bundle build` does not touch `latest.jws`, and says when
  it names another version.
- **`bundle sign` needs the old public key:** it signs a version again only
  if the old signature verifies and every file has its digest. After a
  leak, the authority signs from its own offline copy, never from the
  served folder: whoever has the old key could have changed that one.

### What this does for R-22

A newer version that someone holds back is noticed at the latest when
the pointer expires. A key revoked while a connector cannot reach the
authority is noticed the same way. A connector with a fixed version, or a
refresh of 0, sees a rotation or a revoked key only at its next start.
For the others a rotation is seen within the refresh
time plus the DID cache time, about 65 minutes by default. R-22 closes
when 1.8 ships, with these times written in the risk. An authority
without a pointer keeps today's risk of a version held back.

## Options not taken

- **`expires` in the manifest.** Breaks every 1.x connector (frozen
  schema).
- **A second `kid` for the bundle key during a rotation.** 1.x
  connectors refuse it. (The pointer has its own `kid`; 1.x connectors
  never read it.)
- **One key for bundles and pointers.** The key would have to be online
  to renew the pointer, and a stolen one could sign bundles.
- **The issuer renews the pointer itself.** It would need the right to
  sign while it runs. A scheduled command does the same with less.
- **Remember in each connector that a pointer was seen,** and require
  it from then on. The DID document says it already, also to a new
  connector, and lets the authority stop. The recorded pointer is used
  only while the DID document cannot be read.
- **A new version of the same transit key in OpenBao.** Between the
  rotation and the end of the signing the DID document would have no
  bundle key, and the issuer could not restart.
- **Stop when the pointer has expired.** Turns an authority outage into
  a dataspace outage.

## Consequences

- New: `latest.jws` and its route, the commands `bundle renew` and
  `bundle sign`, the pointer key's settings on the issuer, two gauges
  (stale, not trusted; in `telemetry/metrics.rs`, fixed attributes
  only), a migration in the connector's database. Each gets its line in
  [STABILITY](../STABILITY.md) where that applies.
- An authority that uses a pointer must renew it. One missed renewal
  makes every connector that follows `latest` warn, and nothing else.
- DEPLOYING gets the steps for both keys; OPERATING gets what a stale or
  distrusted bundle means and what to do.
- [TD-01](../RISKS_AND_TECHNICAL_DEBTS.md#td-01) stays open: this is
  still Portitor's own format. It follows TUF's roles without taking
  TUF itself; adopting TUF as a whole is a 2.0 question.
