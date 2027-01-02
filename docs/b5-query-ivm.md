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
CI commit: `00a9eb40809f16590b448cf369a69cb5ebcf01552051acf6c45560edaac95a8c`.
Later commits add docs, a named `REQUERY_DIRTY_THRESHOLD` const, and
upgrade tests. They do not change drain, storage, or bench measurement
code, so the measurement code equals the head.

Local host: Linux 6.12.120+, Intel(R) Xeon(R) Processor, 4 cores. rustc
1.101.0 (4fe83d837 2026-12-22). Native `yomi-b5` profile: `release`
(`opt-level = 3`, `lto = fat`, `codegen-units = 1`). `query_ivm` bench
profile: `bench` (inherits `release`, `debug = 2`). WASM profile:
`wasm-release` in Google Chrome 159.0.8154.112, Dedicated Worker, OPFS
`opfs-sahpool`, `crossOriginIsolated false`.

CI runners: GitHub `ubuntu-latest`, Ubuntu 26.04.1 LTS, image
`ubuntu-26.04` version `20261220.41.1`. Same rustc pin and `release`
profile for `yomi-b5`.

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

Measured on the local host, 8 warmup, 100 samples, median. Pre-fix is the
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

## Native results, local host (`yomi-b5`, release)

Commit `16ae7f3a035a3aab1fc072c1cdac99b593abcdcdfdd25e8217b8893a440e3f22`.
Local Xeon host. Profile `release`.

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

## Native results, b3 ubuntu (`yomi-b5`, release)

Commit `00a9eb40809f16590b448cf369a69cb5ebcf01552051acf6c45560edaac95a8c`.
Runner `b3 (ubuntu-latest)`. Profile `release`. Lines copied from the job
log.

| rows | mix | arm | median_ns | p99_ns | ci95_low | ci95_high |
| --- | --- | --- | --- | --- | --- | --- |
| 40 | realistic | A | 90057 | 128760 | 89727 | 90558 |
| 40 | realistic | B | 137616 | 157584 | 137175 | 138087 |
| 40 | all-dirty | A | 200263 | 221052 | 199752 | 200593 |
| 40 | all-dirty | B | 198299 | 235870 | 189834 | 198961 |
| 200 | realistic | A | 131345 | 159287 | 130624 | 132106 |
| 200 | realistic | B | 204190 | 241490 | 202718 | 204902 |
| 200 | all-dirty | A | 535118 | 546239 | 527223 | 536620 |
| 200 | all-dirty | B | 528926 | 560685 | 524899 | 537211 |
| 5000 | realistic | A | 183943 | 206485 | 182991 | 184664 |
| 5000 | realistic | B | 374167 | 436654 | 369428 | 383916 |
| 5000 | all-dirty | A | 604055 | 652657 | 596882 | 631738 |
| 5000 | all-dirty | B | 604587 | 666953 | 600560 | 623111 |

```
b5 gate p99_ns 206485 limit 250000
```

Gate margin: 206485 ns p99 against 250000 ns.

b3 components:

| rows | mix | interest_ns | sql_dirty_ns | sql_all_ns |
| --- | --- | --- | --- | --- |
| 40 | realistic | 150 | 63638 | 107610 |
| 40 | all-dirty | 100 | 148086 | 146072 |
| 200 | realistic | 141 | 95528 | 159036 |
| 200 | all-dirty | 100 | 380750 | 377604 |
| 5000 | realistic | 131 | 131905 | 287285 |
| 5000 | all-dirty | 91 | 457753 | 453836 |

b3 write-tx: `p99 2391518000` ps. Latest main b3 ubuntu write-tx:
`p99 1351660000` ps.

## Native results, tier1 ubuntu (`yomi-b5` via bench-honesty.sh, release)

Commit `00a9eb40809f16590b448cf369a69cb5ebcf01552051acf6c45560edaac95a8c`.
Runner `tier1 (ubuntu-latest)`. Profile `release`. Lines copied from the
job log.

| rows | mix | arm | median_ns | p99_ns | ci95_low | ci95_high |
| --- | --- | --- | --- | --- | --- | --- |
| 40 | realistic | A | 40612 | 60742 | 40521 | 40671 |
| 40 | realistic | B | 64618 | 76226 | 64458 | 64768 |
| 40 | all-dirty | A | 97808 | 116326 | 97498 | 97988 |
| 40 | all-dirty | B | 96927 | 119590 | 96766 | 97107 |
| 200 | realistic | A | 62865 | 120141 | 62755 | 63155 |
| 200 | realistic | B | 99331 | 107783 | 99079 | 99561 |
| 200 | all-dirty | A | 268697 | 519495 | 268115 | 271090 |
| 200 | all-dirty | B | 272942 | 337781 | 272182 | 274786 |
| 5000 | realistic | A | 96616 | 175766 | 95845 | 97357 |
| 5000 | realistic | B | 207554 | 254996 | 206402 | 207885 |
| 5000 | all-dirty | A | 332032 | 493476 | 330640 | 335177 |
| 5000 | all-dirty | B | 330810 | 360605 | 329929 | 332874 |

```
b5 gate p99_ns 175766 limit 250000
```

tier1 components:

| rows | mix | interest_ns | sql_dirty_ns | sql_all_ns |
| --- | --- | --- | --- | --- |
| 40 | realistic | 40 | 32519 | 55944 |
| 40 | all-dirty | 30 | 74783 | 74082 |
| 200 | realistic | 40 | 46941 | 80121 |
| 200 | all-dirty | 30 | 187484 | 187363 |
| 5000 | realistic | 40 | 68895 | 150718 |
| 5000 | all-dirty | 30 | 232442 | 231901 |

tier1 `query_ivm` bench (`bench` profile):

```
query_ivm rows 40 mix realistic A median_ns 40441 p99_ns 61353 ci95 40372 40501 B median_ns 64548 p99_ns 72569 ci95 64467 64618
query_ivm rows 40 mix all-dirty A median_ns 99410 p99_ns 108855 ci95 99221 99641 B median_ns 99180 p99_ns 110507 ci95 98840 99451
query_ivm rows 200 mix realistic A median_ns 65869 p99_ns 85960 ci95 65739 65990 B median_ns 105429 p99_ns 135134 ci95 105229 105640
query_ivm rows 200 mix all-dirty A median_ns 295206 p99_ns 326013 ci95 294235 297190 B median_ns 288666 p99_ns 311000 ci95 287926 290500
query_ivm rows 5000 mix realistic A median_ns 95775 p99_ns 109926 ci95 95524 96015 B median_ns 209457 p99_ns 243498 ci95 208746 210338
query_ivm rows 5000 mix all-dirty A median_ns 336159 p99_ns 360225 ci95 335377 338542 B median_ns 337871 p99_ns 368477 ci95 336399 339904
```

## `query_ivm` bench, local host (`bench` profile)

Commit `16ae7f3a035a3aab1fc072c1cdac99b593abcdcdfdd25e8217b8893a440e3f22`.

| rows | mix | A median_ns | A p99_ns | A ci95 | B median_ns | B p99_ns | B ci95 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 40 | realistic | 71265 | 77453 | 70772 72020 | 110020 | 127170 | 109608 110750 |
| 40 | all-dirty | 168790 | 219290 | 167740 171385 | 168377 | 215458 | 167911 169555 |
| 200 | realistic | 110136 | 124683 | 109690 110518 | 175759 | 232060 | 175163 176350 |
| 200 | all-dirty | 465592 | 690257 | 465072 466522 | 468624 | 527020 | 466739 471804 |
| 5000 | realistic | 160418 | 176155 | 159576 161382 | 348922 | 426881 | 346318 351879 |
| 5000 | all-dirty | 566941 | 591718 | 565562 568069 | 566635 | 666559 | 565003 568111 |

## Components, local host (median_ns, `yomi-b5`)

List components time the stamp scan. Keyed watches still use
`entity_row_into`.

| rows | mix | interest | sql-dirty scan | sql-all scan |
| --- | --- | --- | --- | --- |
| 40 | realistic | 85 | 55267 | 92183 |
| 40 | all-dirty | 57 | 127809 | 125098 |
| 200 | realistic | 99 | 83863 | 139916 |
| 200 | all-dirty | 76 | 335332 | 340733 |
| 5000 | realistic | 83 | 117427 | 253312 |
| 5000 | all-dirty | 65 | 399416 | 397624 |

## Alloc counts (`AllocTag`, 100 samples)

Live bytes stayed flat on every arm. Other tags stayed 0. Counts are the
`ours` deltas from the local `yomi-b5` run on the measurement commit.
Realistic A rose from 2400 to 2600 because phase 2 keyed reads of the
changed rows add allocations; live bytes stay flat. The steady-state
no-change NativeStore drain stays at 7.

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

Chrome `performance.now()` reports 0.1 ms steps. Each of 100 samples times
a batch of 20 drains and divides. The printed field is the p99 of those
20-drain averages: `p99_batch_avg_query_ms`. The 0.80 ms gate is unchanged.

Local host, measurement commit:

```
ok query p99_batch_avg_query_ms 0.435 p50_batch_avg_query_ms 0.300 n 100 batch 20 timer_ms 0.1
```

CI wasm-gate on `00a9eb40`:

```
ok persistent p99_ms 6.500 p50_ms 4.400 n 100
ok query p99_batch_avg_query_ms 0.595 p50_batch_avg_query_ms 0.340 n 100 batch 20 timer_ms 0.1
```

0.595 ms ≤ 0.80 ms. The existing write-tx probe budget (`p99_ms` ≤ 12) is
unchanged.

## v11 write amplification

`rev` is a trailing column on both rank indexes, and every Put increments
`rev`, so every Put rewrites those index entries. Local measurement: seed
5,000 ITEM rows, then 4 warmup plus 20 timed `apply_entity_ops` Keep/Keep
rewrites of all 5,000 rows. Host is the local Xeon machine. Profile is
`release` with `opt-level = 3`, `lto = fat`, `codegen-units = 1`,
`panic = abort`.

Pre-v11 commit `d1b3abfc59dccc6425b147c8fd8d66728b8006ea0952eafae37bf0a37b5f57bf`:

```
put_5000 median_ns 24850294 p99_ns 31505455 min_ns 24641563 max_ns 31505455
```

v11 measurement commit `16ae7f3a035a3aab1fc072c1cdac99b593abcdcdfdd25e8217b8893a440e3f22`:

```
put_5000 median_ns 25303922 p99_ns 37323203 min_ns 24912225 max_ns 37323203
```

## Crossover and threshold

In the realistic mix, A wins at every size on b3 ubuntu, tier1 ubuntu, and
the local host.

In the all-dirty mix, A and B tie on median. A's p99 tail is sometimes
worse: on tier1 ubuntu, 200-row all-dirty A p99 519495 vs B 337781, with
medians 268697 vs 272942.

There is no switching threshold. A dirty-fraction switch would only matter
when everything is dirty, and there the medians tie. Dirty-only drain
stays. `yomi_query::REQUERY_DIRTY_THRESHOLD` is `None`. DBSP stays out of
v1.
