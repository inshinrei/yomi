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

Host: Linux 6.12.120+, Intel Xeon, 4 cores. Native profile: `release`
(`opt-level = 3`, `lto = fat`). WASM profile: `wasm-release` in Google Chrome
159.0.8154.112, Dedicated Worker, OPFS `opfs-sahpool`, `crossOriginIsolated
false`.

## Protocol

- Dataset: NativeStore / WebStore with 40, 200, or 5,000 ITEM rows, 10 live
  queries, 1 mutated row per sample. Mutation is committed before the timed
  window.
- Mix `realistic`: 1 kind-wide ITEM list, 4 parent-scoped ITEM lists, 1
  SETTINGS list, 1 OTHER list, 3 keyed watches. Mutating ITEM 1 dirties 3 of
  10 queries.
- Mix `all-dirty`: 10 kind-wide ITEM lists. Mutating ITEM 1 dirties all 10.
- Arm A (IVM): `note_applied` Keep/Keep, then `drain_deltas` of dirty queries
  only. Payload edits of painted rows patch by keyed `SELECT rev, bytes`.
- Arm B (naive re-query): `mark_dirty` covering keys so every live query is
  dirty, then the same `drain_deltas` re-reads every query's prepared
  statement and diffs.
- Warmup 8, samples 100, CI seed `0xF030`, 256 bootstrap draws.
- `black_box` on delta counts. Same seed rows and mutation for A and B.
- Timed window is note + drain. The SQLite write sits outside the clock.

## Native results (`yomi-b5`, release)

Earlier 1-row A/B table, still the IVM vs re-query verdict:

| rows | mix | arm | median_ns | p99_ns | ci95_low | ci95_high |
| --- | --- | --- | --- | --- | --- | --- |
| 40 | realistic | A | 31539 | 35947 | 31344 | 31783 |
| 40 | realistic | B | 157976 | 179880 | 156906 | 158445 |
| 40 | all-dirty | A | 39304 | 52362 | 39153 | 39588 |
| 40 | all-dirty | B | 275339 | 295166 | 274657 | 276425 |
| 200 | realistic | A | 34902 | 54380 | 34679 | 35198 |
| 200 | realistic | B | 299094 | 332689 | 298053 | 300021 |
| 200 | all-dirty | A | 39603 | 51145 | 39416 | 40016 |
| 200 | all-dirty | B | 895364 | 921976 | 893520 | 896890 |
| 5000 | realistic | A | 34979 | 39222 | 34823 | 35270 |
| 5000 | realistic | B | 705369 | 980802 | 702071 | 708102 |
| 5000 | all-dirty | A | 40153 | 44395 | 40069 | 40473 |
| 5000 | all-dirty | B | 1209213 | 1293686 | 1206797 | 1211304 |

Post-review 5,000-row realistic A p99 65250 ns ≤ 250000 ns.

## Patch vs scan as write count grows

5,000-row store, 10 kind-wide lists, Keep/Keep edits of painted rows.
Measured with `PATCH_WRITE_CAP` temporarily at 256 so the patch path still
ran above the eventual cap.

| writes | patch median_ns | patch p99_ns | scan median_ns | scan p99_ns |
| --- | --- | --- | --- | --- |
| 1 | 40830 | 47362 | 1229298 | 1355163 |
| 16 | 146107 | 160303 | 1238997 | 1276254 |
| 32 | 256539 | 272235 | 1246477 | 1332500 |
| 48 | 368455 | 389266 | 1260432 | 1317479 |
| 64 | 477078 | 547929 | 1268841 | 1360519 |
| 96 | 697602 | 714960 | 1289157 | 1485229 |
| 128 | 911978 | 1496517 | 1308723 | 1394791 |
| 160 | 1136382 | 1171490 | 1323748 | 1370878 |
| 192 | 1349457 | 1408795 | 1340114 | 1426557 |
| 256 | 1775557 | 1828918 | 1378458 | 1459075 |

Patch wins through 160 writes. At 192 the medians tie. At 256 scan wins.
`PATCH_WRITE_CAP = 160`.

After the cap landed, writes 192 and 256 take the scan path, so both arms
match.

## Components (median_ns)

| rows | mix | interest | sql-dirty scan | sql-all scan |
| --- | --- | --- | --- | --- |
| 40 | realistic | 92 | 80494 | 140640 |
| 200 | realistic | 115 | 154854 | 263933 |
| 5000 | realistic | 96 | 265104 | 621556 |
| 5000 | all-dirty | 83 | 1069541 | 1064592 |

Interest lookup is tens to hundreds of nanoseconds. Full list scans dominate
arm B. Arm A payload edits skip those scans.

## Alloc counts (`AllocTag`, 100 samples)

Live bytes stayed flat on every arm. Other tags stayed 0.

| rows | mix | A ours count delta | B ours count delta |
| --- | --- | --- | --- |
| 40 | realistic | 2400 | 3100 |
| 40 | all-dirty | 4500 | 4500 |
| 200 | realistic | 2400 | 3100 |
| 200 | all-dirty | 4500 | 4500 |
| 5000 | realistic | 2400 | 3100 |
| 5000 | all-dirty | 4500 | 4500 |

## WASM

`scripts/web-store-probe.sh` seeds 5,000 rows, 10 realistic queries, mutates
1 row, and times note + drain.

Chrome `performance.now()` on this host reports 0.1 ms steps. A single
drain sits near that step, so each of 100 samples times a batch of 20
drains and divides. Effective resolution is 0.005 ms. The 0.80 ms gate is
unchanged.

```
ok query p99_query_ms 0.170 p50_query_ms 0.095 n 100 batch 20 timer_ms 0.1
```

0.170 ms ≤ 0.80 ms. The existing write-tx probe budget (`p99_ms` ≤ 12) is
unchanged.

## Crossover and threshold

IVM vs full re-query: no crossover. Dirty-only drain always won at 40, 200,
and 5,000 rows, including the all-dirty mix.

The configured threshold is the patch cap: `PATCH_WRITE_CAP = 160`, plus
the rule that every recorded write is Keep/Keep. Above 160 writes, or when
any write is not Keep/Keep, drain scans. `mark_dirty` also forces a scan.

Verdict: IVM always wins at these sizes. DBSP stays out of v1.
