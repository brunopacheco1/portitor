<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# Benchmarks

What Portitor does under the load a dataspace puts on it, measured
for release 0.12; later releases are compared with the one before
(1.2 in [Data plane](#data-plane), 1.3 in
[1.3 compared with 1.2](#13-compared-with-12-on-sqlite-and-on-postgresql)). Architecture principle 4 asks for these numbers every
release; until 0.11 they were in
[ADR 0002](adr/0002-technology-stack.md), section 7.

> **Read this first.** These numbers compare one release with the
> next, on one small shared machine with every party on it. They are
> **not a capacity promise**. Your network, TLS, disk and data source
> will set other numbers. Run `scripts/bench.sh` on your own hardware
> before you plan capacity.

- **Date:** 2026-11-19.
- **Commit:** the 0.12 branch `r012-bench`, on top of `9472407` (0.11.0
  plus the 2026-11-18 review), with `panic = "abort"` removed.
- **Machine:** a shared cloud virtual machine (KVM): 4 virtual CPUs
  (Intel Xeon, 2.10 GHz), 15 GB memory, a virtual disk of unknown type
  (reported as rotational), Linux 6.18, Rust 1.97.0. Other work can run
  on the same host, so single values move from run to run.
- **Build:** release binaries for `x86_64-unknown-linux-gnu` (the
  release images are static musl builds). Logs at `warn`.
- **Setup:** everything on the one machine over plain HTTP, without
  TLS: an issuer, a provider and a consumer (each a connector and an
  identity, with DCP on every DSP message), a data source and the load
  tool. They share the 4 CPUs, so the load tool and the data source
  take part of what is measured.
- **Spread:** where a measure is cheap it ran 3 times; the tables give
  the median and, in brackets, the lowest and highest run.

## The reference load

Negotiations are rare in real health data platforms; data transfers
are many, long and large, and the history grows for years:

- Findata (Finland) issued 316 data permits in 2024 (second-hand
  source: [Quantify Research](https://quantifyresearch.com/2025/03/26/quantify-leads-with-most-findata-permits-issued-in-2024-for-an-rwe-provider/)).
- UK Biobank counts 7,653 approved applications in total, more than
  3,800 projects in progress and 30 PB of data
  ([annual report 2025](https://www.ukbiobank.ac.uk/uk-biobank-annual-report-2025)).
- The HDR UK Gateway lists more than 1,100 datasets
  ([ELIXIR-UK, 2025](https://elixiruknode.org/news/2025/health-data-research-gateway-joins-elixir-uk-services/)).

So one negotiation per second is already far above what such a
platform sees (316 a year is fewer than one a day), and what matters
is the data plane under many parallel and long pulls, and the stored
history. The load agreed with the maintainer (2026-11-18):

| Area | Load |
|---|---|
| Data plane, parallel | 100 and 1,000 pulls at the same time |
| Data plane, large | one 10 GB pull |
| Data plane, long | a pull that runs longer than its token lives |
| Stored history | 10,000 negotiations, agreements and transfers |
| Catalog | 100, 1,000 and 10,000 datasets |
| Negotiation | 1 per second |
| DCP cost | as in 0.5, now with the status list cache |

## Results

### Footprint

`scripts/measure.sh`, 3 runs.

| Measure | 0.12 | 0.11 code, same machine | Target (ADR 0002) |
|---|---|---|---|
| Binary size, connector / identity / issuer | 14.7 / 10.6 / 10.2 MB | 12.9 / 9.4 / 9.1 MB | — |
| Connector start to first healthy answer (includes resolving its DID and a token from its STS) | 24 ms (23 to 25) | not measured | < 1 s |
| Idle memory (RSS), connector / identity / issuer | 14.4 / 13.1 / 12.3 MB | not measured | < 30 MB |
| Peak memory, 50 clients sending catalog requests for 20 s: connector with DCP / without | 42.0 / 18.2 MB | not measured | — |

The binaries grew by 13.9%, 13.3% and 12.9%. The only difference
between the two builds is `panic = "abort"` and the panic handling
that replaces it ([SECURITY-ASSURANCE](SECURITY-ASSURANCE.md#what-a-panic-does)):
the code that unwinds is now in the binary. Image sizes were not
measured here (no Docker on this machine).

### Data plane

`scripts/bench.sh parallel large long`. The data source makes its
bytes up and sends them as fast as the reader takes them. "Direct" is
the same download with the same tool, straight from the data source.
Time to first byte is from sending the request to the first byte of
the answer's body.

| Load | Through the provider | Direct | Provider's memory (RSS) |
|---|---|---|---|
| 100 pulls started at once, 64 MiB each | first byte p50 74 ms (70 to 93), p99 149 ms (121 to 168); 4,306 MB/s in total (4,158 to 4,328) | first byte p50 14 ms, p99 32 ms; 7,926 MB/s (7,657 to 8,870) | peak 85 MB (17 MB before) |
| 1,000 pulls started at once, 8 MiB each | first byte p50 474 ms (303 to 972), p99 1,449 ms (1,319 to 2,170); 1,893 MB/s (1,724 to 2,022) | first byte p50 93 ms, p99 915 ms; 3,430 MB/s (2,806 to 4,839) | peak 923 MB (21 MB before) |
| One pull of 10 GiB (1 run) | 2,177 MB/s; 4.9 s | 2,755 MB/s; 3.9 s | 14 MB before, 19 MB during, peak 19 MB: flat |
| One pull of 20 s with a token that lives 5 s | **not cut**: all 13,107,200 bytes arrived after 20.1 s. A second request with the same token got 401 | — | — |

What this says:

- **Throughput** through the provider is 54% (100 pulls), 55% (1,000)
  and 79% (one pull) of the direct download. The provider reads and
  writes every byte, on CPUs it shares with the source and the reader,
  so half is the expected floor here. No pull failed.
- **Memory per pull.** One large pull is flat at 19 MB, whatever its
  size: the data is streamed, not kept. But each pull in flight costs
  memory: about 0.7 MB at 100 pulls and 0.9 MB at 1,000, so 1,000
  pulls at once took 923 MB. Plan memory for the number of pulls in
  flight, not for their size.
- **Time to first byte at a burst.** 1,000 requests arriving in the
  same instant wait: the public server works on 256 requests at once
  (`MAX_CONCURRENT_REQUESTS`; a pull holds its place only until its
  answer starts), and all share 4 CPUs with the tool that sends them.
  The direct download shows the same shape (p99 915 ms). Each pull
  needs two connections at the provider, so the open files limit must
  be above twice the number of pulls (`ulimit -n`; the script sets
  16,384).
- **Long pulls.** The token is checked when the request arrives, not
  while the body is sent. A download that has started runs to its end
  after the token expired; a new request needs a new transfer, since
  tokens are not renewed
  ([TD-10](RISKS_AND_TECHNICAL_DEBTS.md#td-10)). The 60 s request time
  limit also ends when the answer starts.
- **Small answers can wait 40 ms.** About 5% of the 1 KiB pulls of the
  next section took 43 ms instead of 0.1 ms. The servers do not set
  `TCP_NODELAY`: when the answer's headers and its small body go out as
  two writes, the second waits for the reader's acknowledgement. A
  trial build with `TCP_NODELAY` on the public listener brought the p99
  from 43 ms to 0.4 ms. Not changed in 0.12; pulls larger than a
  network packet are not affected.

**1.2 compared with 1.1** (2026-11-26, the 1.2 exit criterion: within
10 %). The same machine (4 CPUs, a cloud container), the release
binaries of 1.1.0 (`ef7f4ca`) and of the 1.2 branch, `parallel` run
five times each, in turns, so 15 runs per load and version: 100 pulls
4,516 MB/s with 1.1 and 4,547 MB/s with 1.2 (medians, +0.7 %), first
byte p50 44 ms and 47 ms; 1,000 pulls 2,060 MB/s and 2,157 MB/s
(medians; runs spread from about 900 to 4,100 MB/s on both, so only
"no worse" can be read from them); no pull failed. One pull of 2 GiB:
2,490 and 2,532 MB/s. The long pull and the TD-40 load gave the same
results with both. The data plane's path for a request did not change
in 1.2 except that it reads the source from its own flow instead of
the dataset copy.

### Stored history

`scripts/bench.sh history`. A new negotiation, a transfer start, a
token check and a 1 KiB pull, one at a time, first against empty
databases, then after 10,000 negotiations with an agreement and a
started transfer each were stored (made 16 at a time through the
consumer's management API: 146 s, 68 per second). Then the provider's
database file is 25.9 MB and the consumer's 15.9 MB. Each run is 50
negotiations and transfers, so its p99 is close to its slowest one.

| Measure | Empty databases | With 10,000 stored |
|---|---|---|
| New negotiation, request to `FINALIZED` (both connectors, DCP on each of its messages; includes up to 2 ms of polling) | p50 11.7 ms (11.6 to 11.7), p99 22.5 ms (21.4 to 36.1) | p50 11.7 ms (11.5 to 11.8), p99 20.7 ms (15.6 to 25.9) |
| Transfer start, request to `STARTED` | p50 8.1 ms (8.0 to 8.2), p99 13.2 ms (8.9 to 34.9) | **p50 37.9 ms (36.2 to 40.1), p99 52.3 ms (47.4 to 76.7)** |
| Data token check (a wrong token for a known transfer: refused with 401 after the transfer is read; about 74,000 checks per run) | p50 0.06 ms, p99 0.14 ms (0.13 to 0.16) | p50 0.06 ms, p99 0.12 ms (0.11 to 0.12) |
| 1 KiB pull, time to first byte | p50 0.12 ms, p99 43.9 ms (see above) | p50 0.14 ms, p99 43.3 ms |
| Provider's peak memory | — | 29 MB |

What this says:

- Negotiations and token checks do not slow down with 10,000 stored.
- **A transfer start gets slower with every stored negotiation**: 30 ms
  more at 10,000, about 3 ms per 1,000. The provider finds the
  agreement of a transfer request by reading every stored negotiation
  (`Agreements::finalized` in the connector's stores). At 100,000
  stored negotiations a transfer start would take about 0.3 s. It
  needs a lookup by agreement id; not changed in 0.12.
- While the stored history was made, 2 to 4 transfer requests per run
  (3 runs of 6,000 to 10,000) were refused with HTTP 400 and the
  transfer ended `TERMINATED`. The
  consumer shows a negotiation `FINALIZED` when the provider's
  finalization message arrives; the provider records `FINALIZED` only
  when that message is acknowledged. A transfer requested in between
  finds no finalized agreement. It happened only with 16 at a time, never
  one at a time; the provider logs nothing for it. Asking again
  works. Release 0.13 closes this: such a request is accepted and the
  refusal is logged (ADR 0007, amendment for 0.13); not measured again.

### Catalog

`scripts/bench.sh catalog`. One client, 20 catalog requests one after
the other per run, each with a fresh DCP token (the provider checks the
caller on every request); the time is the request without getting the
token. A dataset here has one offer and one distribution. The catalog
is one answer: there is no paging.

| Datasets | Answer size | Request | Provider's peak memory |
|---|---|---|---|
| 100 | 26 kB | p50 1.6 ms (1.2 to 1.6), slowest 2.5 ms (1.9 to 5.4) | 15 MB |
| 1,000 | 257 kB | p50 2.8 ms (2.8 to 3.1), slowest 4.0 ms (3.4 to 7.5) | 27 MB |
| 10,000 | 2.57 MB | p50 13.0 ms (12.9 to 13.7), slowest 25.1 ms (22.5 to 29.3) | 150 MB |

Size and time grow in step with the number of datasets, about 257
bytes and 1.2 µs per dataset; memory about 13 kB per dataset. Note for
consumers: Portitor's own DSP client reads answers up to 64 kB
(`MAX_ANSWER`), which is a catalog of about 250 such datasets. Today no
Portitor code reads a catalog
([TD-38](RISKS_AND_TECHNICAL_DEBTS.md#td-38)); the call that will must
allow more.

### Negotiation at one per second

`scripts/bench.sh negotiation`. 30 negotiations per run, one started
each second through the consumer's management API, timed until the
consumer shows `FINALIZED`.

| Measure | Result |
|---|---|
| Request to `FINALIZED` | p50 15.8 ms (14.3 to 15.9), slowest 21.6 ms (20.0 to 22.4) |

In trial runs before these, one negotiation in 30 took 0.5 s once and
2.1 s once. No warning was logged and it did not happen again in 9
later runs; the cause is not known.

### Cost of DCP

`scripts/measure.sh` with `TCK_CONNECTOR`, 3 runs: catalog requests of
`tck/datasets.json`, with DCP (a fresh token each) and without (the
test-only `tck` build with one fixed header). From 0.11 the issuer's
status list is cached for 5 minutes
(`PORTITOR_STATUS_LIST_CACHE_SECONDS`); in 0.5 it was fetched on every
request.

| | Without DCP | With DCP, 0.12 | With DCP, 0.5 (ADR 0002) |
|---|---|---|---|
| One client: DSP request p50 / p99 | 0.12 / 0.27 ms | 1.63 / 2.49 ms | 1.82 / 2.91 ms |
| One client: token from the consumer's STS p50 / p99 | — | 0.36 / 0.63 ms | 0.28 / 0.53 ms |
| 50 clients: requests per second | 23,751 (23,643 to 24,456) | 2,935 (2,909 to 2,958) | 1,667 |
| 50 clients: DSP request p50 / p99 / p99.9 | 2.0 / 4.6 / 7.5 ms | 13.9 / 25.8 / 32.4 ms | 24.3 / 66.0 / 94.0 ms |
| 50 clients: token p50 / p99 | — | 2.2 / 10.3 ms | 1.8 / 18.7 ms |
| Errors | 0 | 0 | 0 |

DCP still adds about 2 ms to an idle DSP request (0.4 ms for the
consumer's token, 1.5 ms at the provider). Under load the provider now
answers 8 times fewer requests than without DCP; in 0.5 it was 13
times. The 0.5 numbers come from another machine of the same kind, so
only the ratios compare. This is the second measurement
[R-29](RISKS_AND_TECHNICAL_DEBTS.md#r-29) asked for. What is left per
request: the caller's presentation is queried and verified every time
([TD-07](RISKS_AND_TECHNICAL_DEBTS.md#td-07)).

## TD-40: do negotiations slow the data plane down?

Each store is one SQLite connection behind one lock, and every write
waits for the disk (`synchronous=FULL`); the HTTP handlers call it
directly ([TD-40](RISKS_AND_TECHNICAL_DEBTS.md#td-40)). The rule agreed
with the maintainer (2026-11-18): the database calls move to blocking
threads **if**, with 100 parallel pulls and 1 negotiation per second,
the data plane's p99 time to first byte more than doubles against the
same pulls alone, or passes 100 ms.

`scripts/bench.sh td40`: 100 pulls in flight for 30 s (each 320 KiB
from a source that takes 0.4 s to send it, started again when it
ends: 7,400 pulls per run), alone and while new negotiations run
through the same provider. 3 runs.

| Load next to the 100 pulls | Time to first byte p50 | Time to first byte p99 | Slowest |
|---|---|---|---|
| None | 1.2 ms (1.1 to 1.3) | 9.2 ms (7.6 to 39.2) | 13.8 ms (13.1 to 46.0) |
| 1 negotiation per second | 1.1 ms (0.9 to 1.2) | 8.5 ms (6.4 to 9.4) | 13.7 ms (12.6 to 14.2) |
| 10 negotiations per second | 1.0 ms (1.0 to 1.0) | 9.0 ms (7.1 to 9.8) | 15.1 ms (11.4 to 15.4) |
| As many as 16 clients can make: 260 per second | 2.5 ms (2.5 to 2.8) | 14.5 ms (14.4 to 14.7) | 23.4 ms (20.6 to 25.7) |

**Result: no need.** With 1 negotiation per second the p99 is 8.5 ms
against 9.2 ms alone: it did not double and is far below 100 ms. The
database calls stay where they are; no code changed.

**The measured limit:** at 260 negotiations per second, the most this
pair of connectors made on this machine, the p99 was 14.5 ms, 1.6
times the pulls alone, still inside the rule. The rule was not broken
at any rate we could produce. The negotiations themselves took p50
61 ms and p99 92 ms at that rate, against 16 and 26 ms at one per
second: the lock and the disk limit negotiations, not pulls. (One run
of the pulls alone had a p99 of 39 ms; the 43 ms wait for small writes
described above is the likely cause.)

## 1.3 compared with 1.2, on SQLite and on PostgreSQL

Release 1.3 keeps every state in the database, so several processes can
share it ([ADR 0029](adr/0029-several-replicas.md)). This part measures
what that costs.

- **Date:** 2026-11-27.
- **Where the 1.2 numbers come from:** measured again in the same
  session on the same machine, not taken from earlier sections (those
  ran with larger loads). The code is
  [`aaee8dd`](https://github.com/brunopacheco1/portitor/commit/aaee8dd7a0618527a3cba05b24c701dade344173),
  which is the code of tag
  [v1.2.0](https://github.com/brunopacheco1/portitor/releases/tag/v1.2.0)
  plus a docs-only close-out. 1.3 is
  [`25bcb82`](https://github.com/brunopacheco1/portitor/commit/25bcb82f00b2fd99fb0b796f246b01c996a8b614)
  on the release branch, built from a fixed copy of the tree. Both ran
  the same `scripts/bench.sh`.
- **Raw results:** every `key=value` line, the PostgreSQL changes to the
  script and the script that takes the medians are in
  [benchmarks/1.3](benchmarks/1.3/README.md).
- **Machine:** the same kind as above (4 virtual CPUs, Intel Xeon
  2.10 GHz, 15 GB, Linux 6.18, Rust 1.97.0). Nothing else ran during
  the final round; the load was logged every 10 s to check that.
- **Load:** `scripts/bench.sh` with every part, but smaller than the
  sections above: `BENCH_LARGE_GB=2`, `BENCH_HISTORY=2000`,
  `BENCH_SECONDS=15`, `BENCH_RUNS=3`. Medians of 3 runs. The history,
  catalog and negotiation parts were run a second time on both versions
  to check the changes of more than 10 %.
- **PostgreSQL:** PostgreSQL 16 on the same machine, over local TCP
  without TLS. Each component (issuer, two identities, two connectors)
  had a new database of its own for each part. `bench.sh` has no
  database setting yet, so an adapted copy of it was used.

| Measure | 1.2 | 1.3 on SQLite | 1.3 on PostgreSQL |
|---|---|---|---|
| 100 pulls of 64 MiB at once, MB/s | 4,234 | 5,006 (+18 %) | 4,260 (+1 %) |
| 1,000 pulls of 8 MiB at once, MB/s | 1,638 | 1,930 (+18 %) | 1,556 (−5 %) |
| 1,000 pulls, first byte p99 | 1,388 ms | 1,444 ms | 1,506 ms |
| One pull of 2 GiB, MB/s | 2,358 | 2,287 (−3 %) | 2,093 (−11 %) |
| Long pull (20 s, token of 5 s) | not cut, then 401 | the same | the same |
| New negotiation p50, with 2,000 stored | 11.3 ms | **14.7 ms (+31 %)** | 29.3 ms |
| Transfer start p50, with 2,000 stored | 7.8 ms | 8.0 ms | 19.1 ms |
| Data token check p99 | 0.11 ms | 0.09 ms | 0.58 ms |
| Storing 2,000 negotiations, 16 at a time | 10.9 s | **15.0 s (+38 %)** | 33.6 s |
| Provider's database after that | 6.3 MB | 7.0 MB | 19.6 MB |
| Catalog of 100 / 1,000 / 10,000 datasets, p50 | 1.7 / 2.7 / 14.2 ms | **3.1 / 5.2 / 35.6 ms** | 5.2 / 8.6 / 47.8 ms |
| Catalog of 10,000, provider's peak memory | 159 MB | 98 MB (−38 %) | 110 MB |
| Negotiation at one per second, p50 | 12.9 ms | **18.8 ms (+46 %)** | 34.5 ms |
| TD-40: 100 pulls alone / with as many negotiations as possible, MB/s | 80.6 / 79.7 | 80.6 / 79.2 | 80.3 / 77.1 |

What this says:

- **The data plane did not get slower.** Throughput on SQLite is the
  same or higher; the TD-40 rule still holds on both databases.
- **The catalog is about twice as slow on SQLite, and uses less
  memory.** 1.3 reads the catalog from the database on each request
  instead of keeping a copy in the process (the maintainer's choice for
  1.3, 2026-11-26), so every replica answers the same. It costs about
  2 µs per dataset; 10,000 datasets take 36 ms instead of 14 ms. The
  second round gave the same (+83 %, +95 %, +144 %).
- **A negotiation step is about 3.5 ms slower on SQLite.** The second
  round gave +30 % to +34 % (+12 % at one per second). 1.4 counted
  the statements: a provider step went from 2 commits to up to 6 (the
  lease rows of each message and the used token ids), and none can be
  removed without losing safety with several replicas. It is
  [TD-73](RISKS_AND_TECHNICAL_DEBTS.md#td-73), moved to 1.12 with TD-40.
- **On PostgreSQL every database step is a round trip over the
  network**, so control-plane steps (negotiation, transfer start,
  catalog) take about 2 to 2.6 times as long as on SQLite, and the data
  token check goes from 0.1 to 0.6 ms because each pull reads its
  transfer from the database. Data throughput stays within 11 % of 1.2.
  The stored history takes about 3 times the space. With TLS or a
  database on another machine the round trips cost more.
- The provider's memory in the history part is about 3 MB higher (every
  round showed it); small.

The two-process test (`scenarios/two-party/run-replicas.sh`: two
processes of each component behind a round-robin proxy, one stopped in
the middle) passed on the same commit.

## 1.4: the catalog with access policies

Release 1.4 can give each dataset an access policy, checked on every
catalog request with the caller's credentials
([ADR 0019](adr/0019-credential-constraints.md), amendment in 1.4;
[TD-13](RISKS_AND_TECHNICAL_DEBTS.md#td-13)). This part measures the
catalog only; the other parts did not change in 1.4.

- **Date:** 2026-11-27.
- **Code:** 1.3.0 is [`b41bd46`](https://github.com/brunopacheco1/portitor/commit/b41bd464b79d63b198fcd8cf3c3c05a6c4adaa1f)
  (tag [v1.3.0](https://github.com/brunopacheco1/portitor/releases/tag/v1.3.0)),
  measured again in the same session; 1.4 is
  [`e8e71c5`](https://github.com/brunopacheco1/portitor/commit/e8e71c5abc4d75029fc368f89f8c42426f2aba5c)
  on the release branch. The 1.3 numbers of the section above came
  from another machine, so they are not compared here.
- **Raw results:** [benchmarks/1.4](benchmarks/1.4/README.md).
- **Machine:** the maintainer's laptop: 12th Gen Intel Core i3-1215U,
  8 CPUs, 7.6 GB, Linux 7.2, Rust 1.100.0, release builds for
  `x86_64-unknown-linux-gnu`, SQLite. The desktop was in use: the load
  average was 3 to 7 (median 6), so single values move more than on
  the machine above.
- **Load:** `scripts/bench.sh catalog` with `BENCH_RUNS=3`, two rounds;
  medians of the 6 runs of each version. `BENCH_ACCESS_POLICY=1` (new
  in 1.4) gives every dataset an access policy on the caller's
  `MembershipCredential`, which the caller meets: so every dataset is
  shown, and no extra presentation query is needed.

| Measure | 1.3.0 | 1.4 | 1.4, every dataset with an access policy |
|---|---|---|---|
| Catalog of 100 / 1,000 / 10,000 datasets, p50 | 17.2 / 21.2 / 36.9 ms | 16.4 / 20.9 / 38.9 ms | 17.1 / 22.6 / 48.3 ms |
| Catalog of 10,000, p99 | 50.2 ms | 47.5 ms | 55.4 ms |
| Catalog of 1,000 / 10,000, provider's peak memory | 25 / 104 MB | 26 / 108 MB | 36 / 203 MB |

What this says:

- **Without access policies, 1.4 answers as fast as 1.3.0.** Every
  difference is within 6 %, less than the spread between the runs.
  Memory is 4 % to 5 % higher.
- **An access policy on every dataset costs about 1 µs per dataset**:
  10,000 datasets take 48 ms instead of 39 ms (+24 %), 1,000 take 23 ms
  instead of 21 ms. Each policy is read from the database and checked
  on each request, as the catalog itself is since 1.3.
- **It nearly doubles the provider's peak memory for a catalog of
  10,000** (203 MB against 108 MB): the access policies of all datasets
  are held during the request. A data space with that many datasets,
  each with its own access policy, should give the provider the
  memory, or keep policies on the datasets that need them.
- Not measured: an access policy that needs a credential type beyond
  the membership, which adds one presentation query per catalog
  request (the cost of a query is in [Cost of DCP](#cost-of-dcp)).

## 1.5: the catalog checks access policies while it reads

In 1.5 the catalog request checks each dataset's access policy while
the datasets are read from the database, once per distinct policy, and
keeps only the datasets it shows
([TD-78](RISKS_AND_TECHNICAL_DEBTS.md#td-78)). Before, it read every
dataset with its access policy and checked them after.

- **Date:** 2026-11-29.
- **Code:** before is
  [`8fd7169`](https://github.com/brunopacheco1/portitor/commit/8fd7169)
  (the 1.5 branch); after is that code with the TD-78 change.
- **Raw results:** [benchmarks/1.5](benchmarks/1.5/README.md).
- **Machine:** the maintainer's laptop, as in 1.4 (12th Gen Intel Core
  i3-1215U, 8 CPUs, 7.4 GB, Linux 7.2), Rust 1.97.0, release builds,
  SQLite. The laptop was shared with two other builds; the load average
  was 3 to 7.
- **Load:** `scripts/bench.sh catalog` with `BENCH_RUNS=3` and
  `BENCH_ACCESS_POLICY=1`, six rounds of each version, in turn. Three
  rounds of "after" and one of "before" ran while another build used
  the CPUs, and their times doubled for both; the table takes the
  other rounds (5 before, 3 after) and gives the median and, in
  brackets, the lowest and highest run. The peak memory of all six
  rounds of each is in the same range. New in 1.5: `bench.sh` also
  prints the peak before the first request
  (`catalog_<size>_provider_peak_rss_before_kb`: start and harvest).

| Measure, every dataset with an access policy | Before | After |
|---|---|---|
| Catalog of 1,000 / 10,000, p50 | 22.9 / 53.1 ms (48.5 to 60.3) | 20.7 / 45.7 ms (41.9 to 87.3) |
| Provider's peak memory, catalog of 10,000 | 200 MB (198 to 205) | 143 MB (143 to 143) |
| Provider's peak memory, catalog of 1,000 | 36 MB (36 to 39) | 31 MB (31 to 31) |
| Of which before the first request, 10,000 | 103 MB | 104 MB |

What this says:

- **The catalog requests add 39 MB instead of 97 MB** to the
  provider's memory for 10,000 datasets: 143 MB against 200 MB at the
  peak. The access policies are no longer held during the request.
  Without access policies the catalog requests add about 35 MB,
  before and after (peak 106 MB in both).
- **The rest of the gap to a catalog without access policies is the
  harvest**, not the request: the provider's peak before the first
  request is 103 MB with an access policy on every dataset and 70 MB
  without. TD-78 did not change the harvest.
- **Requests are a little faster**: 46 ms instead of 53 ms for 10,000
  datasets, as each distinct policy is read and checked once. The
  slowest request of a run jumps to several hundred milliseconds now
  and then in both versions, under the laptop's other load.
- The answer has the same size in every run of both versions
  (2,570,266 bytes for 10,000 datasets); a test checks that the bytes
  are the same (`the_catalog_checked_while_read_answers_as_before`).
- Not measured: 10,000 different access policies. The catalog request
  then checks each one, as before, but does not keep them. The scopes
  to ask for are still collected from all distinct policies at once
  ([TD-78](RISKS_AND_TECHNICAL_DEBTS.md#td-78)).

## 1.6: a signature in OpenBao

In 1.6 the identity's key may stay in OpenBao
([ADR 0033](adr/0033-key-custody-with-openbao.md)): each token and
presentation the identity signs is then a call to OpenBao's transit
engine instead of a signature in the process. This measures what that
call costs ([R-29](RISKS_AND_TECHNICAL_DEBTS.md#r-29)).

- **Date:** 2026-12-02.
- **Code:** commit `484d7e1` (1.6 before the tag).
- **Machine:** the maintainer's laptop, as in 1.5 (12th Gen Intel Core
  i3-1215U, 8 CPUs, 7.4 GB, Linux 7.2), Rust 1.97.0, release builds,
  SQLite. Not quiet: four stuck processes of another program each kept
  one CPU busy during every run, so half the CPUs were taken; the load
  average was 8 to 16. Both modes ran under the same load, in turn.
- **OpenBao:** `quay.io/openbao/openbao:2.7.3` in dev mode, in rootless
  Podman 4.9.3 on the same machine, reached over plain HTTP on
  `127.0.0.1` through Podman's port forwarding. A production OpenBao is
  on another machine, over TLS: each call then costs a network round
  trip more.
- **Load:** `scripts/measure.sh` as in [Cost of DCP](#cost-of-dcp), and
  with `MEASURE_OPENBAO=1` (new in 1.6): the provider's and the
  consumer's identities keep their keys in OpenBao, the issuer its PEM
  file (it signs nothing per request). Three rounds of each mode, in
  turn, 20 seconds of load each; the table gives the median and, in
  brackets, the lowest and highest run. The scratch folder (keys,
  SQLite files) was on `tmpfs` (`TMPDIR=/dev/shm`), see below.

| Measure | Key in a PEM file | Key in OpenBao |
|---|---|---|
| One client: token from the consumer's STS p50 / p99 | 0.24 / 0.35 ms | 1.53 / 4.21 ms |
| One client: DSP request with DCP p50 / p99 | 1.70 / 2.07 ms | 3.28 / 7.43 ms |
| 50 clients: requests per second | 1,721 (1,648 to 1,746) | 671 (669 to 681) |
| 50 clients: DSP request p50 / p99 / p99.9 | 22.2 / 70.8 / 156 ms | 48.2 / 125 / 193 ms |
| 50 clients: token p50 / p99 | 3.7 / 18.4 ms | 21.8 / 55.3 ms |
| Identities' peak memory, provider / consumer | 17 / 22 MB | 24 / 27 MB |
| Errors | 0 | 0 |

What this says:

- **One signature in OpenBao costs about 1.3 ms** on this machine
  (STS token: 1.53 ms against 0.24 ms). A DSP request with DCP waits
  for two more signatures at the provider's side (its STS token for
  the presentation query, and the consumer's presentation), and takes
  3.3 ms instead of 1.7 ms.
- **Under load the provider answers 2.6 times fewer requests** (671
  against 1,721 per second with 50 clients). The OpenBao container
  shared the four free CPUs with the five Portitor processes and the
  load tool; on a machine of its own OpenBao would take less from them.
- **On disk, SQLite hides it.** A first round of 5 seconds with the
  scratch folder on the laptop's disk gave 10.5 ms (PEM) and 17.5 ms
  (OpenBao) for one client, and 92 requests per second in both modes
  with 50 clients: each request waits for the disk (SQLite with
  `synchronous=FULL`) far longer than for its signatures. The 0.12
  numbers of [Cost of DCP](#cost-of-dcp) are not reached on this disk.
- **For R-29:** OpenBao about doubles the time DCP adds to an idle DSP
  request and divides the throughput under load by about 2.5, on top of
  the cost R-29 already accepts. A participant that needs the
  throughput keeps its key in a PEM file; OpenBao is optional.

## TD-45: memory per running pull (1.7)

[Data plane](#data-plane) found about 0.8 MB per pull in flight
([TD-45](RISKS_AND_TECHNICAL_DEBTS.md#td-45)). This measures where it
goes.

- **Date:** 2026-12-04.
- **Code:** commit `67e98da` (the 1.7 branch), release build, and the
  same build with the change below.
- **Machine:** the maintainer's laptop, as in 1.6, shared with three
  other builds; each run in its own network namespace.
- **Load:** the `parallel` part of `scripts/bench.sh`, with 100 and 400
  pulls of 8 MiB started at once instead of 100 × 64 MiB and
  1,000 × 8 MiB (the laptop has 7 GB). Three runs each; memory is the
  provider's RSS before the first run and its peak over the three.

| Provider | 100 pulls: RSS before, peak | 400 pulls: RSS before, peak | Per pull (100 to 400) | Throughput, 400 pulls |
|---|---|---|---|---|
| 1.7 as it was | 23 MB, 142 MB | 26 MB, 429 MB | 0.96 MB | 1,472 to 1,543 MB/s |
| Reads from the source at most 64 KiB at once | 23 MB, 95 MB | 25 MB, 192 MB | 0.32 MB | 1,538 to 1,643 MB/s |

What this says:

- **Two thirds of it was the read buffer towards the data source.**
  hyper's HTTP/1 client grows its read buffer up to about 408 KiB per
  connection (8 KiB + 100 × 4 KiB, `DEFAULT_MAX_BUFFER_SIZE` in hyper
  1.x) when the source sends faster than the reader takes. The data
  plane now reads its sources (HTTP and object storage) with a client
  that caps it at 64 KiB (`https_client_for_streams` in
  `portitor-runtime/src/http.rs`); one read can still be up to 128 KiB,
  as the `bytes` crate may keep a larger buffer than asked.
- **Throughput did not change** (100 pulls: 1,568 to 1,642 MB/s before,
  1,389 to 1,766 MB/s after). No pull failed.
- **The remaining 0.32 MB** per pull is most likely the public server's
  write queue towards the reader (hyper queues up to 16 buffers) and
  each pull's own state. Not measured further.

## Method and how to reproduce

```sh
# the binaries and the two load tools
cargo build --release -p portitor-connector -p portitor-identity -p portitor-issuer
cargo build --release -p portitor-connector --example bench-load --example dsp-load

# data plane, stored history, catalog, negotiation, TD-40 (about 20 minutes)
CONNECTOR=target/release/portitor-connector \
  BENCH_LOAD=target/release/examples/bench-load scripts/bench.sh

# footprint and the cost of DCP: the connector without DCP is a second build
cargo build --release -p portitor-connector --features tck
cp target/release/portitor-connector /tmp/portitor-connector-tck
cargo build --release -p portitor-connector
for run in 1 2 3; do
  DSP_LOAD=target/release/examples/dsp-load TCK_CONNECTOR=/tmp/portitor-connector-tck \
    scripts/measure.sh target/release/portitor-connector
done
```

`scripts/bench.sh` takes the parts to run as arguments (`parallel`,
`large`, `long`, `history`, `catalog`, `negotiation`, `td40`) and
prints `key=value` lines, one set per run; the tables above are the
medians of those lines. `BENCH_RUNS`, `BENCH_LARGE_GB`, `BENCH_HISTORY`
and `BENCH_SECONDS` change the load; `BENCH_ACCESS_POLICY=1` gives every
dataset an access policy (since 1.4). It needs 2 GB of free memory for
the 1,000 pulls and deletes its files after each part.

| Row | Method |
|---|---|
| Parallel pulls | The consumer negotiates and starts one transfer per pull. The `pulls` mode of `bench-load` then sends all requests at once, each with its transfer's token, and reads every body to the end. The same number of downloads straight from the data source gives "direct". Peak memory is `VmHWM` of the provider's process |
| Large pull | One transfer of a 10 GiB dataset. The data source makes the bytes up, so no file is written. The provider's `VmRSS` is read every 2 s during the pull |
| Long pull | The provider runs with `PORTITOR_DATA_TOKEN_SECONDS=5`; the data source sends 12.5 MB in 20 s |
| Stored history | See the section. The fill is real work: each of the 10,000 is a negotiation and a transfer between the two connectors |
| Catalog | The provider's datasets file has 100, 1,000 or 10,000 datasets; the `catalog` mode of `bench-load` sends the requests and reads the whole answer |
| Negotiation | The `contracts` mode of `bench-load` with `CONTRACTS_PER_SECOND=1` |
| TD-40 | See the section |
| Footprint, DCP cost | `scripts/measure.sh`, unchanged since 0.5; with `MEASURE_OPENBAO=1` (1.6) the identities' keys are in OpenBao |

Limits of these results:

- One machine, shared CPUs, no TLS, no network between the parties.
  Over the internet the round trips of DCP (to the consumer's identity
  and the issuer) cost more than the CPU work measured here.
- The data source is a test tool that makes bytes up at memory speed.
  A real source is slower, and then it, not the provider, limits a
  pull.
- All 10,000 stored negotiations are with one consumer, and so is the
  consumer's history; a real provider has many partners.
- The disk type is not known. Negotiations wait for the disk on every
  write, so their times depend on it most.

## Cost of traces (0.9)

Measured for the 0.9 release, which added traces and metrics
(ADR 0023), and not repeated since. One 4-core machine, 50 clients,
`scripts/measure.sh`, mean of three runs. Runs vary by up to 15%, so
these differences are close to the noise.

| Connector | DSP requests per second |
|---|---|
| 0.8.0 | 2,074 |
| 0.9, export off | 1,909 |
| 0.9, every request traced | 1,820 |
| 0.9, one trace in ten kept | 1,701 |

Sampling did not raise throughput: the spans are made in the process
either way. How to set it: [OPERATING](OPERATING.md#traces-and-metrics).
