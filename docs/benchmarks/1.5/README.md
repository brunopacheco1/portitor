<!--
SPDX-FileCopyrightText: Portitor contributors

SPDX-License-Identifier: Apache-2.0
-->

# 1.5 benchmark: raw results

The output of `scripts/bench.sh catalog` behind
[1.5: the catalog checks access policies while it reads](../../BENCHMARKS.md#15-the-catalog-checks-access-policies-while-it-reads),
2026-11-29, on the maintainer's laptop (12th Gen Intel Core i3-1215U,
8 CPUs, 7.4 GB, Linux 7.2, Rust 1.97.0, SQLite), shared with two other
builds. `BENCH_RUNS=3` for every file. Each file is the `key=value`
lines of one round; its first line names the code.

| File | What ran | Code |
|---|---|---|
| `before-r1.txt` to `before-r6.txt` | the 1.5 branch before the change, every dataset with an access policy (`BENCH_ACCESS_POLICY=1`) | `8fd7169` |
| `td78-r1.txt` to `td78-r6.txt` | the same with the change (TD-78) | this change |
| `before-no-policy-r1.txt`, `before-no-policy-r2.txt` | before the change, datasets without an access policy | `8fd7169` |
| `td78-no-policy-r1.txt`, `td78-no-policy-r2.txt` | with the change, datasets without an access policy | this change |
| [load.txt](load.txt) | the load average every 10 s during the runs | |

The rounds ran in this order: before 1 to 3 and td78 1 (light load,
1.5-minute load average 3 to 6), td78 2 to 4 and before 4 (another
build on the laptop: the times of both doubled, and of
`td78-no-policy-r2` too), td78 5 and 6 and
before 5 and 6 (light load again). The table in BENCHMARKS takes the
light-load rounds, from [summarize.py of 1.3](../1.3/summarize.py):

```sh
cat before-r1.txt before-r2.txt before-r3.txt before-r5.txt before-r6.txt > before.txt
cat td78-r1.txt td78-r5.txt td78-r6.txt > td78.txt
python3 ../1.3/summarize.py before.txt td78.txt
```
