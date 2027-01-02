<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# Read the code in this order

A path through the code for a reader who does not write Rust every day.
It names real files and functions, so you can search for them. When a
line of Rust is hard to read, look the pattern up in
[RUST-IDIOMS](RUST-IDIOMS.md). For the pictures of what you read here,
see the C4 diagrams in [ARCHITECTURE](ARCHITECTURE.md#diagrams-c4-model).

Two rules make the code easier to follow
([ADR 0004](adr/0004-hexagonal-architecture.md)):

- A **domain crate** holds protocol rules and does no I/O. You can read
  it top to bottom without knowing HTTP or SQL.
- Whatever the rules need from outside is a **port**: a `trait`. An
  **adapter** implements it. To find the code behind a port, search for
  `impl <TraitName> for`
  ([RUST-IDIOMS, "Traits"](RUST-IDIOMS.md#traits-ports-and-adapters)).

All paths below start at `crates/`.

## Part 1: the crates, from pure to adapters

Read the first lines of each `lib.rs`: they say what the crate does.

1. `portitor-time/src/lib.rs`. Dates and times. One short file; a good
   warm-up.
2. `portitor-dsp/src/negotiation.rs`. The DSP negotiation states
   (`NegotiationState`), the messages, and one function that is the
   whole state machine: `next_state`. It is a single `match`. Read its
   test `state_machine_matches_the_specification` next to the figure in
   the DSP specification.
3. `portitor-dsp/src/policy.rs`. What Portitor understands of ODRL:
   `validate`, `permissions_hold`, `same_terms`, and for a consumer
   `consumer_may_accept`. A dataset's access policy is in
   `policy/access.rs`.
4. `portitor-dps/src/port.rs` and `portitor-dps/src/state.rs`. The two
   ports between control plane and data plane (`DataPlane`,
   `ControlPlane`) and the data flow states. Small.
5. `portitor-dcp/src/id_token.rs` (`validate_self_issued`) and
   `portitor-dcp/src/credential.rs` (`Credential::verify`). How a token
   and a credential are checked. Leave the rest of `portitor-dcp` and
   all of `portitor-shacl` for when you need them.
6. `portitor-runtime/src/lib.rs`. The list of adapters the three
   binaries share. Read `database.rs` (`Database::open`: how the
   database, PostgreSQL or SQLite, is opened and migrated), then
   `internal_addresses.rs` and `http/connect.rs` (the block on internal
   addresses for URLs a partner chose, R-17), and skim `serve.rs` and
   `panics.rs`.
7. `portitor-connector/src/lib.rs`. The connector: `build`, which
   wires ports to adapters, lists every route and returns the
   `Connector`: the handles of `handles.rs`, one per topic
   (`Negotiations`, `Transfers`, `ProvidedTransfers`, `Harvest`,
   `ProviderCatalogs`, `OutboxLoop`), which the binary and the
   management API call. Its settings (`Config`) are in `config.rs`, the
   catalog routes (`catalog_request`, `dataset`) in `catalog.rs`.
8. `portitor-identity` and `portitor-issuer` have the same shape as the
   connector: `main.rs`, `config.rs`, `lib.rs` with the routes,
   `store.rs` (the store port and its types), `store/migrations.rs`
   (the schema) and `store/database.rs` (its adapter `DatabaseStore`,
   which is `ComponentStore` of
   `portitor-runtime/src/component_store.rs`, with the component's own
   store port on it).

## Part 2: one request, end to end

A consumer asks a Portitor provider for a contract:
`POST /dsp/2025-1/negotiations/request`. The diagram is "C4 Code:
provider contract negotiation" in ARCHITECTURE.

**1. Route.** `portitor-connector/src/lib.rs`, function
`negotiation_routes`. The line with `"{n}/request"` sends this path to
the handler `negotiation::request_new`
([RUST-IDIOMS, "Web handlers"](RUST-IDIOMS.md#web-handlers-axum)).

**2. Who is calling.** Before any handler runs, `auth::require_caller`
(`portitor-connector/src/auth.rs`) checks the caller's DCP token through
the port `CallerVerifier` (`portitor-verifier/src/lib.rs`; its adapter
`DcpVerifier` is in `dcp.rs` there). A bad token never reaches the handler. This
route's answer depends on a policy (`auth::is_policy_route`), so only
the token is checked here, and the caller is handed on as a
`PendingCaller`: its credentials are asked for once the handler knows
which ones the offer needs (ADR 0045). On the other routes the whole
check runs here and the handler gets a `Caller`.

**3. Handler.** `request_new` in `portitor-connector/src/negotiation.rs`
does three things and holds no protocol rule:

- `provider.read(...)` runs the message past the `MessageGuard` port
  and turns the JSON into a `ContractRequestMessage`
  (`inbound::read_message`). Bad JSON stops here with HTTP 400.
- `provider.request_scopes(...)` works out the scopes the offer and its
  dataset's access policy need, and `provider.check(...)` asks the
  caller's Credential Service once, for the membership and those
  (`CallerVerifier::complete`). A refused caller stops here with HTTP
  404; the checked one is a `Caller`.
- `provider.service.request(...)` calls the domain.

**4. Domain service.** `ProviderService::request` in
`portitor-dsp/src/negotiation/provider.rs`. For a new negotiation it
calls `start`, which:

- answers a repeat of a first request (same caller, same `consumerPid`)
  with the negotiation it already started (`negotiation_requested_by`, TD-60);
- checks that the offer is the one in the catalog, and that its
  dataset's access policy, if any, holds for the caller (`check_offer`);
- asks the state machine for the next state (`next_state`, from Part 1);
- builds a `Negotiation` value with a new `provider_pid`;
- decides what the provider sends next (`next`, through the `Decider`
  port) and stores that message in the field `pending`;
- saves it: `self.store.insert(...)`, which adds nothing when a copy
  of the same request was saved meanwhile.

`ProviderService<A>` has one type parameter, `A: ProviderAdapters`,
which names the adapters of its four ports: `A::Store`, `A::Decider`,
`A::Catalog` and `A::Env` (clock and new ids). Tests name fakes; the
connector names the real adapters (`AnyProviderAdapters` in
`portitor-connector/src/ports.rs`; see RUST-IDIOMS, "One type parameter
for the adapters of a service").

**5. Store.** The port is the trait `NegotiationStore`, in the same
file. Its database adapter is `ConnectorStore` in
`portitor-connector/src/store.rs`: `insert` for a new negotiation and
`replace_if` for every later change. `replace_if` writes only if the
row's `version` is the one the caller read, so two messages that arrive
together cannot both win
([ADR 0007](adr/0007-outbox-and-proof-of-delivery.md)).

**6. Answer and outbox.** Back in the handler, `finish` answers the
consumer with HTTP 201 and hands the pending message to
`outbox::deliver` (`portitor-connector/src/outbox.rs`). The message was
saved in step 4, in the same write as the state. So a crash here loses
nothing: at the next start `Provider::resume` sends every pending
message again.

**7. Delivery.** In `outbox.rs`, `send_and_record` makes one round. It
calls `attempt`, which calls `send`: `send` runs the message past the
guard, gets a token (port `Prover`), posts the message (port `Sender`)
and waits between tries; `worth_retrying` decides whether a failure is
tried again. When the consumer acknowledges,
`ProviderService::delivered` moves the negotiation to its next state
with `replace_if`. If the consumer cannot be reached, or refuses the
message (a 4xx, TD-76), `ProviderService::abort` ends the negotiation.

The next messages of the same negotiation (`event`, `verify`,
`terminate`) take the same seven steps. In the service they go through
`handle`, which calls `update` in `portitor-dsp/src/process.rs`: it
reads the negotiation, changes it and writes it with `replace_if`. The
change applies the message with `process::receive`, which also takes
it as proof that our pending message arrived (ADR 0007), then asks the
decider for the next message (`next`).

## The three siblings

Negotiation as provider is one of four services with the same shape
([TD-42](RISKS_AND_TECHNICAL_DEBTS.md#td-42)). Once you can read one,
you can read the others.

The steps they share are written once, in `portitor-dsp/src/process.rs`
(read its module comment first):

- `receive`: apply the counter-party's message; one that fits only the
  state our pending message leads to proves that message arrived, and
  both are applied (ADR 0007);
- `apply_sent`: apply our message once the counter-party has it;
- `update`: read, change, write with `replace_if`, and try again a few
  times when another write came first;
- `is_pending`, `can_abort`, `pending_messages`: what `delivered`,
  `abort` and `pending` check.

Each service implements two traits for the core: `Record` on its
record (`Negotiation`, `ConsumerNegotiation`, `Transfer`,
`ConsumerTransfer`: state, pending message, version) and `Records` on
itself (how it reads and writes its store, and its "not found"
answer). The states and transitions come from `ProcessState`
(`portitor-dsp/src/lib.rs`), which `NegotiationState` and
`TransferState` implement with their `next_state`. What stays in each
service file is what differs: its checks, its decider, the messages it
builds.

| | Domain service (`portitor-dsp/src/`) | Connector adapter (`portitor-connector/src/`) |
|---|---|---|
| All four | `process.rs` (`Record`, `Records`, `receive`, `update`) | `outbox.rs` (`Outbox`) |
| Negotiation, provider | `negotiation/provider.rs` (`ProviderService`) | `negotiation.rs` |
| Negotiation, consumer | `negotiation/consumer.rs` (`ConsumerService`) | `consumer.rs` |
| Transfer, provider | `transfer/provider.rs` (`TransferService`) | `transfer.rs` |
| Transfer, consumer | `transfer/consumer.rs` (`ConsumerTransferService`) | `consumer_transfer.rs` |

**A change to a shared step goes in `process.rs`** and reaches all four.
A change to one service's own rules (a check, a message) may still be
needed in its siblings: check the other three.

The connector keeps every store in its database, PostgreSQL or SQLite
(`store.rs`, `portitor-runtime/src/database.rs`). Unit tests that
need a store in memory find the few that are left in
`portitor-connector/src/test_stores.rs`, which is compiled only for
tests; the integration tests use an in-memory SQLite database.

The consumer side starts at the management API, not at a DSP route:
`start` in `portitor-connector/src/management.rs` calls
`Negotiations::start` (`handles/negotiations.rs`), which calls
`ConsumerService::start`.
From there the steps are the same: state machine, store, outbox.

## Where to go next

- A transfer: `TransferService` adds two ports, `Agreements` and
  `DataFlows`. `DataFlows` leads to the data plane through
  `portitor-connector/src/data_flows.rs` (`SignalingDataFlows`: the
  Data Plane Signaling messages, with the dataset's source in the start
  message's `metadata`). `portitor-dsp/src/transfer/provider/flow_steps.rs`
  runs each data plane step once, after the transfer's write (1.2,
  TD-48). The provider's own steps (read, list, end a transfer, 1.1;
  suspend, start again, complete, `act_own`, 1.6) are
  in `portitor-dsp/src/transfer/provider/own_steps.rs`; their management
  routes in `portitor-connector/src/management/provided_transfers.rs`.
- Who may call a management API (1.7, ADR 0034):
  `portitor-runtime/src/access.rs` (`authorize`, the middleware, and
  `identify`, which checks the key or the token), the crate
  `portitor-oauth2` (the token, its key set and its scopes, no I/O),
  `portitor-runtime/src/audit.rs` (the audit line) and `console/` (the
  operator console, ADR 0035).
- The data plane (1.2, ADR 0028): the crate `portitor-dataplane`. Start
  with its `lib.rs`, a table of its files: `flows.rs` (the flow and its
  store port), `plane.rs` (`HttpDataPlane`), `signaling.rs` (the
  signals), `serving.rs` (`GET /data/{flowId}`), `sources.rs` (reading a
  source), `push.rs` (the push sender, `send`), `access.rs` (the
  `AccessGate` port), `download.rs`, `running_flows.rs`,
  `object_storage.rs` and `audit.rs`. The connector builds it in
  `portitor-connector/src/data_plane.rs` (how `build` starts the data
  plane and serves its route).
- How a provider ends access (ADR 0027, 1.1): `running_flows.rs` (the
  per-flow switch that cuts running downloads) and `download.rs` (the
  body that can be cut, and the check while a download runs), both in
  `portitor-dataplane`; in the connector, `flow_membership.rs`
  (`MembershipGate`, the control plane's side of `AccessGate`: the
  consumer's membership, kept with the flow in `MembershipStore` and
  checked again) and, in `portitor-verifier`, `dcp/membership.rs` (the
  check itself, without the consumer).
- Push and object storage (ADR 0027, 1.1): in `portitor-dataplane`,
  `object_storage.rs` (the S3 client; `object_storage/sigv4.rs` signs,
  `object_storage/xml.rs` reads the few XML answers) and `push.rs` (the
  provider's push sender, `send`). In the connector, `begin_push` and
  `run_push` in `transfer.rs` start it and end the transfer, and
  `receiving.rs` is the consumer's receiving route (`receive`, and push
  tokens; its store in `store/push_receipts.rs`). In the domain:
  `portitor-dsp/src/transfer/provider/push.rs` (the end of a push) and
  `provider/messages.rs` (the provider's messages).
- `portitor-dataplane/src/audit.rs`: the audit line of each pull, push
  sent and push received.
- Signing: `portitor-runtime/src/signer.rs` (the `KeySigner` port, the
  PEM file adapter `FileSigner`, and `key_source` and `from_source`,
  which pick the adapter from the settings), `signer/openbao.rs` (the
  OpenBao transit adapter, ADR 0033), `signer/openbao/bundle_key.rs`
  (the bundle key in OpenBao: one version, a `kid` the caller gives)
  and `signer/key_versions.rs` (`signing_version`: which key version
  signs at a given time).
- The DCP check of step 2 in full:
  `portitor-verifier/src/dcp.rs` (until 1.8 in the connector). Status lists are read and
  cached in `portitor-runtime/src/status_lists.rs` (moved from the
  connector in 1.4), which the identity's credential status check
  (`portitor-identity/src/status_check.rs`, TD-20) uses too.
- Datasets and the bundle: `portitor-connector/src/harvest.rs` and
  `bundle_harvest.rs`. The datasets come from a file
  (`harvest/source.rs`) or a URL (`harvest/url_source.rs`), in one of two
  forms (`harvest/document.rs`). A dataset's access policy is read in
  `harvest/check.rs` and applied in `portitor-dsp/src/catalog.rs`
  (`Requester::may_see`): `CatalogDatasets::visible` checks each
  policy while the store reads the datasets (TD-78).
- The two macros that write types, `type_tag!` (`portitor-dsp/src/lib.rs`)
  and `type_name!` (`portitor-dcp/src/message.rs`): RUST-IDIOMS,
  "Macros", shows what one use writes.

When a file or a function named here is renamed or moved, change this
page in the same pull request.
