<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# ADR 0033: Key custody with OpenBao

- Status: **Accepted** (2026-12-02, by the maintainer; proposed on
  2026-12-01).
- Date: 2026-12-01
- Scope: release 1.6
  ([ROADMAP](../ROADMAP.md#16-keys-and-credentials-released-2026-12-02-as-v160)). Answers
  [TD-05](../RISKS_AND_TECHNICAL_DEBTS.md#td-05) and the custody part of
  [R-20](../RISKS_AND_TECHNICAL_DEBTS.md#r-20). Amends
  [ADR 0029](0029-several-replicas.md), decision D5 (status lists), and
  [ADR 0018](0018-issuer-component.md) (when the holder limit is
  checked): see "Signing outside database transactions".

## Context

The identity and the issuer each sign with one P-256 key, read from a
PEM file (ADR 0015, ADR 0018). Whoever reads the file, or a backup of
it, has the key. A key change needs a new file, the old public key as a
retired key file, and a restart (OPERATING, "Rotating a key").

The maintainer asked for a key custody service, probably OpenBao
(2026-11-15), optional, with the PEM file staying the default. The
release 1.6 exit criterion is "a key change in OpenBao with no
verification gap (tested)".

Facts that shape the decision:

- The domain crates do not sign any more: they build what is signed
  (`portitor_dcp::Unsigned`), and a port signs it
  (`portitor_runtime::signer::KeySigner`, foundation of 1.6). The kid
  stays `<did>#<JWK thumbprint>`.
- OpenBao's transit secrets engine keeps a key with numbered versions,
  signs with any version from `min_encryption_version` up, and its
  "Read key" call gives each version's public key and creation time,
  and `min_decryption_version`, "the minimum version of signature that
  can be verified against"
  ([transit API](https://openbao.org/api-docs/secret/transit/); checked
  against OpenBao 2.7.3, its source and a dev server).
- Verifiers cache DID documents: another Portitor for
  `PORTITOR_DID_CACHE_SECONDS` (300 by default), EDC for its own time.
  A signature by a key version that a verifier's cached document does
  not list is refused.
- Precedent: Eclipse EDC IdentityHub signs with Vault's transit engine
  (module `identity-hub-keypairs-transit`;
  [docs/developer/architecture/vault-transit.md](https://github.com/eclipse-edc/IdentityHub/blob/main/docs/developer/architecture/vault-transit.md),
  "Key Rotation", read on 2026-12-01). After a rotation "Vault adds a
  new key version and begins using it for new signatures" at once.
- Several replicas (ARCHITECTURE, principle 14): two containers must
  agree on which version signs, without state in one process.

## Options

1. **Keep PEM files only.** Simple; the key stays on disk.
2. **OpenBao transit, the newest version signs at once** (as EDC). A
   verifier that cached the DID document before the rotation sees an
   unknown kid until its cache expires: a verification gap.
3. **OpenBao transit, a new version signs only after a delay.** The DID
   document lists every live version at once; the new version signs
   once it is older than the delay, read from OpenBao's creation time.
4. **A PKCS#11 HSM or a cloud KMS.** More products, more code; nothing
   in the roadmap asks for it yet.

## Decision

Option 3, optional, beside the PEM file adapter.

- **Settings** (the same names for the identity and the issuer; each is
  its own process): `PORTITOR_OPENBAO_URL`, `PORTITOR_OPENBAO_TOKEN_FILE`
  (required with the URL), `PORTITOR_OPENBAO_CA_FILE` (optional),
  `PORTITOR_OPENBAO_TRANSIT_MOUNT` (default `transit`),
  `PORTITOR_OPENBAO_KEY` (required with the URL),
  `PORTITOR_OPENBAO_SIGNING_DELAY_SECONDS` (default 300). With the URL
  set the component's key file setting must not be set: both set is
  refused at start, so nobody is unsure which key signs. Another
  `PORTITOR_OPENBAO_*` setting without the URL is refused too. The URL
  is `https://` unless `PORTITOR_ALLOW_HTTP` (the rule of every other
  URL). Retired PEM public key files may still be listed next to the
  OpenBao key: the way from a key file to OpenBao without a gap.
- **Listed keys.** The DID document lists every version from
  `min_decryption_version` to `latest_version`, read with
  `GET /v1/<mount>/keys/<name>`.
- **Which version signs**
  (`portitor_runtime::signer::key_versions::signing_version`, a pure
  function): of the versions from `max(min_decryption_version,
  min_encryption_version)` up, the newest one at least the delay old;
  if none is that old, the oldest of them (one new version only, or an
  operator who raised the minimum before the delay was over). Creation
  times come from OpenBao, so replicas agree up to the difference of
  their clocks; both versions are listed meanwhile.
- **Signing.** `POST /v1/<mount>/sign/<name>` with `key_version`,
  `hash_algorithm=sha2-256`, `marshaling_algorithm=jws`, `prehashed`
  false, `input` = base64 of the JWS signing input (OpenBao hashes it).
  The answer `vault:v<n>:<base64url r||s>` is checked: the version, 64
  bytes, and the signature verifies with the listed key.
- **Cache.** The list of versions is reused for at most 5 seconds and
  at most a quarter of the delay: a new version is in every replica's
  DID document long before any replica signs with it. The cache only
  saves calls.
- **Failures.** Every call waits at most 2 seconds. No answer, 5xx
  (sealed), 429, 401 or 403 is `SignError::Unavailable`: routes answer
  HTTP 503, the readiness check `key` fails and says why. At start, an
  OpenBao that does not answer is logged and the component starts; a
  missing key or a key that is not `ecdsa-p256` stops the start.
- **Token.** Read from its file for every call: OpenBao Agent's
  auto-auth writes and renews it there (a token sink). Sent as
  `Authorization: Bearer`, which OpenBao accepts as well as
  `X-Vault-Token`. Never logged.
- **Gaia-X.** The certificate chain is for one key version. At start
  the chain may be for any listed version (or none, logged). A Gaia-X
  run is refused, with a log line naming both kids, when the chain is
  not for the version that signs now. `x5u` goes on the version the
  chain is for. With a key file nothing changes.
- **Where.** The adapter is
  `crates/portitor-runtime/src/signer/openbao.rs`, on the runtime's own
  HTTP client (an operator-chosen URL: no block on internal addresses).
  `portitor_runtime::signer::key_source` and `from_source` choose the
  adapter, so the identity and the issuer read the same settings.

### Signing outside database transactions

A key store answers over the network and may be slow or down, so no
signature is made while a database transaction is open (maintainer,
2026-12-01, D4). Writes that depend on a signature use compare-and-swap.

- **Credentials** (`crates/portitor-issuer/src/issue.rs`,
  `store/database.rs`): one transaction reserves the request and its
  random status positions (a reservation lasts 30 s, as a lease, plus
  the longest signature with OpenBao, 8 s, per credential);
  the credentials are signed outside any transaction; a second
  transaction writes them only if the request is still reserved by this
  try, and checks the holder limit again. A failed signing frees the
  reservation and writes nothing. This replaces "checked in the same
  transaction that issues" in ADR 0018: the limit still holds, since it
  is checked when the credentials are written. As Eclipse EDC
  `IssuanceProcessManagerImpl`, which signs outside its transactions.
- **Status lists** (`crates/portitor-issuer/src/status_lists.rs`): a
  revocation is recorded in one transaction; the list is signed after
  it and stored only if it holds at least as many revocations as the
  stored one (`status_list.revoked_count`). A revocation is never
  undone, so the list with the most revocations holds all of them. This
  replaces "signs the new status list in the same transaction" in ADR
  0029, D5. Eclipse EDC `CredentialStatusServiceImpl.revokeCredential`
  still signs inside its transaction; here a key store must not hold a
  transaction open. Every replica checks each minute that the stored
  lists are signed by the key that signs now and hold every
  revocation, and signs them again if not (`status_lists::refresh`).
  A list signed by a newer listed key (the signer lists keys newest
  first) counts as up to date, so two replicas whose clocks differ
  around the end of a signing delay do not sign each other's list again
  every minute; a list of an older key, or of a key no longer listed,
  is signed again.

### The bundle key

The schema and vocabulary bundle key ([ADR 0005](0005-schema-and-vocabulary-registry.md))
may be in OpenBao too, as its own transit key, never the issuer's
credential key (maintainer, 2026-12-01, D2). The PEM or JWK file stays
the default and does not change.

- **Signing.** `portitor-issuer bundle build --openbao-key <name>`
  (instead of `--key <PEM file>`) signs with that transit key, reached
  with the issuer's `PORTITOR_OPENBAO_*` settings except
  `PORTITOR_OPENBAO_KEY`. The domain builds what is signed
  (`portitor_dcp::bundle::manifest_to_sign`, the manifest's bytes as
  they are); the `kid` is `<authority>#bundle-key`, not a thumbprint.
- **Listing.** The issuer reads the public key with
  `PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY` (a name, in the same OpenBao
  and mount as its own key) each time it builds its DID document, cached
  as the credential key's versions. It needs only `read` on that key.
  The start refuses the same name as `PORTITOR_OPENBAO_KEY`, and a
  bundle key equal to a listed credential key.
- **One version.** The DID document lists one bundle key, so the
  transit key must have one live version: rotating the bundle key is
  TD-16 (ROADMAP 1.8). With more than one (`min_decryption_version`
  below `latest_version`), `bundle build` refuses to sign and the
  issuer refuses to start; a running issuer logs an error naming TD-16
  and leaves the bundle key out of its DID document. It does not answer
  503 for that: the credential keys in the same document are needed by
  every holder and verifier, and a connector that finds no bundle key
  keeps the bundle it uses. When OpenBao does not answer, the DID
  document is 503, as for the credential key, so verifiers do not cache
  a document without the bundle key.
- **Where.** `crates/portitor-runtime/src/signer/openbao/bundle_key.rs`
  (`OpenBaoBundleKey`), on the same calls as the credential key's
  adapter.

## Consequences

- The private key can stay in OpenBao, not exportable; the component
  holds only a token limited to reading the key and signing with it.
- A rotation is an OpenBao call, then a wait; no restart, no file to
  copy. Old versions keep verifying until the operator raises
  `min_decryption_version`
  ([OPERATING, "Rotating a key in OpenBao"](../OPERATING.md#rotating-a-key-in-openbao)).
- Every signature is a call to OpenBao: a little latency, and OpenBao
  becomes a dependency of the identity's and the issuer's readiness.
- With the default delay a rotated key signs five minutes later. A
  verifier that caches DID documents longer than the delay can still
  see an unknown kid: set the delay to the longest cache time of your
  data space's verifiers.
- A clock difference between OpenBao and a replica shortens or
  lengthens the delay by that difference.
- With Gaia-X, each rotation needs a certificate for the new version
  and a restart with its chain before the next run.
- Tested against a real OpenBao dev server in CI
  (`crates/portitor-runtime/tests/openbao.rs`): a rotation while two
  replicas sign, with a verifier that caches the DID document, refuses
  no signature.

## Amendment in 1.8: rotating the bundle key (accepted 2026-12-22)

"One version" above still holds: the bundle key is rotated to a new
transit key with its own name, not to a new version.
[ADR 0043](0043-bundle-expiry-and-key-rotation.md) has the steps, and
adds a second key that signs only the expiring pointer to the newest
version. Its public key always comes from a file.
