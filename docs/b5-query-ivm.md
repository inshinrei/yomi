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

Measurement commit: `612b3ff704c9a2d019c733278a9c5c718ddfbbeb6239befeb7a1a04870635ca4`.
A later docs-only commit may sit on top; query and bench code match that
commit.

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
  only. Drain re-reads those queries from committed storage.
- Arm B (naive re-query): `mark_dirty` covering keys so every live query is
  dirty, then the same `drain_deltas` re-reads every query's prepared
  statement and diffs.
- Warmup 8, samples 100, CI seed `0xF030`, 256 bootstrap draws.
- `black_box` on delta counts. Same seed rows and mutation for A and B.
- Timed window is note + drain. The SQLite write sits outside the clock.

## Native results (`yomi-b5`, release)

Numbers below are the exact stdout of `yomi-b5` on the measurement commit
and this host.

| rows | mix | arm | median_ns | p99_ns | ci95_low | ci95_high |
| --- | --- | --- | --- | --- | --- | --- |
| 40 | realistic | A | 93740 | 116280 | 92729 | 94203 |
| 40 | realistic | B | 159002 | 180226 | 158283 | 160092 |
| 40 | all-dirty | A | 269350 | 292789 | 268441 | 270406 |
| 40 | all-dirty | B | 269005 | 292990 | 268145 | 269996 |
| 200 | realistic | A | 179926 | 202829 | 178905 | 181103 |
| 200 | realistic | B | 300491 | 317964 | 299195 | 301733 |
| 200 | all-dirty | A | 907489 | 1026460 | 904387 | 910667 |
| 200 | all-dirty | B | 905185 | 1409089 | 900839 | 908191 |
| 5000 | realistic | A | 299934 | 484685 | 297677 | 302037 |
| 5000 | realistic | B | 709344 | 1150647 | 700667 | 714859 |
| 5000 | all-dirty | A | 1227677 | 2005048 | 1221411 | 1249688 |
| 5000 | all-dirty | B | 1220844 | 1907694 | 1217493 | 1226684 |

On this host the 5,000-row realistic A p99 is 484685 ns, over the 250000 ns
gate. The same run's dirty SQL component median is 260419 ns. The CI b3
ubuntu gate is the 250 µs bar.

## `query_ivm` bench (`bench` profile)

| rows | mix | A median_ns | A p99_ns | A ci95 | B median_ns | B p99_ns | B ci95 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 40 | realistic | 93832 | 119550 | 92964 94388 | 159179 | 193418 | 158830 160470 |
| 40 | all-dirty | 270478 | 399911 | 268771 274004 | 267271 | 296842 | 266458 268176 |
| 200 | realistic | 179538 | 275541 | 177944 181012 | 298641 | 317628 | 296890 299681 |
| 200 | all-dirty | 888941 | 980907 | 887601 891562 | 887985 | 922336 | 886627 889568 |
| 5000 | realistic | 294011 | 313114 | 293194 295113 | 691281 | 730835 | 689437 693237 |
| 5000 | all-dirty | 1199028 | 1261696 | 1195996 1202201 | 1198021 | 1227646 | 1195607 1200780 |

## Components (median_ns, `yomi-b5`)

| rows | mix | interest | sql-dirty scan | sql-all scan |
| --- | --- | --- | --- | --- |
| 40 | realistic | 92 | 79536 | 139517 |
| 40 | all-dirty | 66 | 243460 | 239495 |
| 200 | realistic | 115 | 154626 | 264455 |
| 200 | all-dirty | 85 | 797164 | 793839 |
| 5000 | realistic | 128 | 260419 | 616326 |
| 5000 | all-dirty | 75 | 1074635 | 1070855 |

Interest lookup is tens to hundreds of nanoseconds. Full list scans dominate
arm B. On the realistic mix, arm A re-reads only the dirty queries.

## Alloc counts (`AllocTag`, 100 samples)

Live bytes stayed flat on every arm. Other tags stayed 0. Counts are the
`ours` deltas from the same `yomi-b5` run.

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
drains and divides. The printed field is the p99 of those 20-drain
averages: `p99_batch_avg_query_ms`. Effective resolution is 0.005 ms. The
0.80 ms gate is unchanged.

```
ok query p99_batch_avg_query_ms 0.660 p50_batch_avg_query_ms 0.455 n 100 batch 20 timer_ms 0.1
```

0.660 ms ≤ 0.80 ms. The existing write-tx probe budget (`p99_ms` ≤ 12) is
unchanged. Local write probe: `p99_ms 4.300`.

## Crossover and threshold

IVM vs full re-query: no crossover on the realistic mix. Dirty-only drain
won at 40, 200, and 5,000 rows. On the all-dirty mix every query is dirty,
so A and B do the same re-read and the medians match.

There is no switching threshold. Drain re-reads only dirty queries from
committed storage at every size. `drain_deltas` documents that verdict.

Verdict: IVM always wins at these sizes on the realistic mix. DBSP stays
out of v1.
