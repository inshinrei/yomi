# B5: IVM dirty-bitset vs indexed SQLite re-query

F-030 honesty report. Criterion is not on the crate allowlist, so the A/B
bench uses the existing honesty harness (warmup, sample count, median, p99,
95% CI bootstrap).

## Commands

```
cargo run --release --locked -p yomi-bench --bin yomi-b5 --features count-alloc
cargo bench --locked -p yomi-bench --bench query_ivm --features count-alloc
bash scripts/web-store-probe.sh
```

Measurement commit: `16ae7f3a035a3aab1fc072c1cdac99b593abcdcdfdd25e8217b8893a440e3f22`.
A later docs-only commit may sit on top; query, storage, and bench code match
that commit.

Host: Linux 6.12.120+, Intel(R) Xeon(R) Processor, 4 cores. rustc 1.101.0
(4fe83d837 2026-12-22). Native `yomi-b5` profile: `release` (`opt-level = 3`,
`lto = fat`, `codegen-units = 1`). `query_ivm` bench profile: `bench`
(inherits `release`, `debug = 2`). WASM profile: `wasm-release` in Google
Chrome 159.0.8154.112, Dedicated Worker, OPFS `opfs-sahpool`,
`crossOriginIsolated false`.

CI b3 ubuntu numbers for the pushed head land in the PR body after the
push. If CI and this host disagree, both tables stay, each with its host.

## Protocol

- Dataset: NativeStore / WebStore with 40, 200, or 5,000 ITEM rows, 10 live
  queries, 1 mutated row per sample. Mutation is committed before the timed
  window.
- Mix `realistic`: 1 kind-wide ITEM list, 4 parent-scoped ITEM lists, 1
  SETTINGS list, 1 OTHER list, 3 keyed watches. Mutating ITEM 1 dirties 3 of
  10 queries.
- Mix `all-dirty`: 10 kind-wide ITEM lists. Mutating ITEM 1 dirties all 10.
- Arm A (IVM): `note_applied` Keep/Keep, then `drain_deltas` of dirty queries
  only. List drain scans `(local, rev)` and fetches bytes only for new or
  changed rows.
- Arm B (naive re-query): `mark_dirty` covering keys so every live query is
  dirty, then the same `drain_deltas` re-reads every query and diffs.
- Warmup 8, samples 100, CI seed `0xF030`, 256 bootstrap draws.
- `black_box` on delta counts. Same seed rows and mutation for A and B.
- Timed window is note + drain. The SQLite write sits outside the clock.

## Drain breakdown (5,000 rows, one dirty kind list, 1 mutated row)

Measured on this host, 8 warmup, 100 samples, median. Pre-fix is the
dirty-only blob scan on `d1b3abfc`. Post-fix is the two-phase scan on the
measurement commit.

Pre-fix:

| step | median_ns | ours alloc median |
| --- | --- | --- |
| full list drain | 140969 | 9 |
| SQL visit 256 blobs, borrow only | 141225 | 7 |
| SQL visit plus copy into LiveRow bytes | 132671 | 7 |
| keyed `entity_row_into` of the changed row | 23397 | 7 |
| drain minus copy visit (diff and delta) | 8298 | |

Copying 256 blobs into reused `LiveRow` buffers was not the cost. The SQL
visit that reads those blobs was. Diff and delta build were about 8 µs.

Post-fix:

| step | median_ns | ours alloc median |
| --- | --- | --- |
| full list drain | 77917 | 10 |
| SQL visit 256 blobs, borrow only | 138682 | 7 |
| SQL stamp scan of 256 `(local, rev)` | 61359 | 7 |
| keyed `entity_row_into` of the changed row | 21833 | 7 |

The stamp scan plus one keyed read is the new list drain. The blob visit
stays available for callers that still need every payload.

## Native results (`yomi-b5`, release)

Numbers below are the exact stdout of `yomi-b5` on the measurement commit
and this host.

| rows | mix | arm | median_ns | p99_ns | ci95_low | ci95_high |
| --- | --- | --- | --- | --- | --- | --- |
| 40 | realistic | A | 71738 | 85550 | 70915 | 72951 |
| 40 | realistic | B | 111144 | 126245 | 110338 | 112449 |
| 40 | all-dirty | A | 168749 | 184884 | 167960 | 170484 |
| 40 | all-dirty | B | 168753 | 185843 | 168044 | 169259 |
| 200 | realistic | A | 110975 | 128780 | 110036 | 111828 |
| 200 | realistic | B | 178132 | 195230 | 177363 | 179148 |
| 200 | all-dirty | A | 470809 | 519436 | 469006 | 473955 |
| 200 | all-dirty | B | 469123 | 736979 | 468076 | 471475 |
| 5000 | realistic | A | 163262 | 209744 | 162260 | 164610 |
| 5000 | realistic | B | 349131 | 599756 | 346122 | 351891 |
| 5000 | all-dirty | A | 576455 | 641918 | 574663 | 578083 |
| 5000 | all-dirty | B | 574692 | 634123 | 572820 | 576754 |

5,000-row realistic A p99 209744 ns ≤ 250000 ns on this host.

## `query_ivm` bench (`bench` profile)

| rows | mix | A median_ns | A p99_ns | A ci95 | B median_ns | B p99_ns | B ci95 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 40 | realistic | 71265 | 77453 | 70772 72020 | 110020 | 127170 | 109608 110750 |
| 40 | all-dirty | 168790 | 219290 | 167740 171385 | 168377 | 215458 | 167911 169555 |
| 200 | realistic | 110136 | 124683 | 109690 110518 | 175759 | 232060 | 175163 176350 |
| 200 | all-dirty | 465592 | 690257 | 465072 466522 | 468624 | 527020 | 466739 471804 |
| 5000 | realistic | 160418 | 176155 | 159576 161382 | 348922 | 426881 | 346318 351879 |
| 5000 | all-dirty | 566941 | 591718 | 565562 568069 | 566635 | 666559 | 565003 568111 |

## Components (median_ns, `yomi-b5`)

List components now time the stamp scan. Keyed watches still use
`entity_row_into`.

| rows | mix | interest | sql-dirty scan | sql-all scan |
| --- | --- | --- | --- | --- |
| 40 | realistic | 85 | 55267 | 92183 |
| 40 | all-dirty | 57 | 127809 | 125098 |
| 200 | realistic | 99 | 83863 | 139916 |
| 200 | all-dirty | 76 | 335332 | 340733 |
| 5000 | realistic | 83 | 117427 | 253312 |
| 5000 | all-dirty | 65 | 399416 | 397624 |

Interest lookup is tens to hundreds of nanoseconds. On the realistic mix,
arm A re-reads only the dirty queries.

## Alloc counts (`AllocTag`, 100 samples)

Live bytes stayed flat on every arm. Other tags stayed 0. Counts are the
`ours` deltas from the same `yomi-b5` run. Realistic A rose from 2400 to
2600 because phase 2 keyed reads of the changed rows add allocations; live
bytes stay flat. The steady-state no-change NativeStore drain stays at 7.

| rows | mix | A ours count delta | B ours count delta |
| --- | --- | --- | --- |
| 40 | realistic | 2600 | 3300 |
| 40 | all-dirty | 5500 | 5500 |
| 200 | realistic | 2600 | 3300 |
| 200 | all-dirty | 5500 | 5500 |
| 5000 | realistic | 2600 | 3300 |
| 5000 | all-dirty | 5500 | 5500 |

## WASM

`scripts/web-store-probe.sh` seeds 5,000 rows, 10 realistic queries, mutates
1 row, and times note + drain.

Chrome `performance.now()` on this host reports 0.1 ms steps. A single
drain sits near that step, so each of 100 samples times a batch of 20
drains and divides. The printed field is the p99 of those 20-drain
averages: `p99_batch_avg_query_ms`. Effective resolution is 0.005 ms. The
0.80 ms gate is unchanged.

```
ok query p99_batch_avg_query_ms 0.435 p50_batch_avg_query_ms 0.300 n 100 batch 20 timer_ms 0.1
```

0.435 ms ≤ 0.80 ms. The existing write-tx probe budget (`p99_ms` ≤ 12) is
unchanged. Local write probe: `p99_ms 4.200`.

## Crossover and threshold

On the realistic mix, dirty-only drain beat full re-query at 40, 200, and
5,000 rows.

On the all-dirty mix every query is dirty, so A and B do the same re-read.
Medians match within noise: 40-row A 168749 vs B 168753; 200-row A 470809
vs B 469123; 5,000-row A 576455 vs B 574692. That is a tie, not a
reproducible B win, so QueryEngine still has no switching threshold.

Drain re-reads only dirty queries from committed storage at every size.
`drain_deltas` documents that verdict.

Verdict: IVM wins on the realistic mix at these sizes. All-dirty is a tie.
DBSP stays out of v1.
