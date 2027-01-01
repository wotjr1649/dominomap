# SQL name index performance on Windows

On 10,000 synthetic files with 40,007 nodes and 39,999 edges, indexing SQL names cut the median time to build a new database by **79% with legacy** and **72% with Tree-sitter**. All 28 measured pairs favored the index. Peak working set increased by about 14 MiB. These results apply to this declaration-heavy fixture on this PC. Smaller workloads and updates had mixed results.

## Paired first builds

On 2027-01-01, each pair ran the scan and index release builds sequentially over the same generated `nodes` directory, each with its own new SQLite file. The first executable alternated for each reader. After two warmup pairs, each version went first seven times. The [pair records](sql-index-pairs.csv) retain all timings, execution order and process peaks. All 32 pairs including warmups had identical normalized database contents and byte-identical `trace --details` output.

| Reader | Scan median (s) | Index median (s) | Median ratio | Scan range (s) | Index range (s) | Scan peak MiB | Index peak MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| legacy | 5.948 | 1.252 | 4.75× | 3.270–9.086 | 0.617–3.101 | 48.102 | 62.617 |
| tree-sitter | 7.653 | 2.174 | 3.52× | 4.891–10.333 | 1.205–3.926 | 48.863 | 63.180 |

Ratios divide the scan median by the index median. Ranges and peaks exclude warmups. Times include process launch, reading, parsing, graph construction, SQLite and output. The OS cache was left intact. This is an end-to-end comparison. The [lookup cost model](sql-analysis.md#sql-destination-lookup) explains why removing repeated scans can matter as both declarations and references grow. All declarations contribute to the temporary index, which increases memory use even for a small change.

## Paired unchanged queries

As a control, both builds queried the same existing database for the 10,000-file `nodes` workload. The executable order alternated each round. Each command had two warmup rounds and 14 measured rounds per reader. Outputs remained identical and the normalized graph stayed unchanged. The table gives median times and maximum working sets over the measured rounds. Positive changes mean longer queries.

| Reader | Command | Scan ms | Index ms | Change | Scan MiB | Index MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| legacy | trace | 438.071 | 396.411 | -9.5% | 8.355 | 8.336 |
| legacy | impact | 438.826 | 441.197 | +0.5% | 8.336 | 8.312 |
| legacy | find | 409.977 | 489.770 | +19.5% | 9.578 | 9.547 |
| tree-sitter | trace | 306.683 | 313.551 | +2.2% | 8.344 | 8.328 |
| tree-sitter | impact | 302.068 | 330.638 | +9.5% | 8.340 | 8.312 |
| tree-sitter | find | 378.244 | 379.132 | +0.2% | 9.582 | 9.559 |

These queries still read and hash files. The temporary index is absent on this path. The control shows no consistent speedup across commands. Timing differences on this path limit how much of a change between separate runs can be attributed to SQL resolution.

## All 18 configurations

The [216 side-by-side records](sql-index-scale.csv) pair the [previous measurements](scale-benchmark.md) with a later sweep on the same PC, using the same generator, two readers and release settings. Each row matches on reader, shape, size, state, command, scanned file count, bytes, nodes, edges, sample count and check. Each run used a 120-second limit, a 2 GiB memory cap, a 50% CPU cap and one job at a time. The [harness](../tools/measure_scale.py) uses fresh synthetic inputs. Source generation and equality checks are outside the timers.

The table shows the first `trace` on a new database in milliseconds and the maximum CLI peak working set in MiB across the 12 records per configuration. These runs took place at different times. The first times are single observations. See the [shape definitions](scale-benchmark.md#experiment-design) for the controlled changes in bytes, links and declarations.

| Files | Shape | Reader | Scan ms | Index ms | Scan MiB | Index MiB |
| ---: | --- | --- | ---: | ---: | ---: | ---: |
| 100 | standard | legacy | 49.561 | 50.079 | 7.418 | 7.395 |
| 100 | standard | tree-sitter | 38.741 | 68.677 | 7.980 | 7.953 |
| 1,000 | standard | legacy | 82.370 | 239.887 | 9.172 | 9.523 |
| 1,000 | standard | tree-sitter | 111.130 | 217.473 | 9.656 | 10.066 |
| 1,000 | wide | legacy | 2412.370 | 267.207 | 9.199 | 9.582 |
| 1,000 | wide | tree-sitter | 155.248 | 378.832 | 9.742 | 10.066 |
| 1,000 | dense | legacy | 90.657 | 193.772 | 10.082 | 10.508 |
| 1,000 | dense | tree-sitter | 142.700 | 471.848 | 10.574 | 10.910 |
| 1,000 | nodes | legacy | 119.145 | 126.048 | 12.117 | 13.879 |
| 1,000 | nodes | tree-sitter | 163.256 | 225.204 | 12.570 | 14.242 |
| 10,000 | standard | legacy | 590.659 | 750.064 | 25.926 | 29.734 |
| 10,000 | standard | tree-sitter | 772.191 | 1019.185 | 26.637 | 30.332 |
| 10,000 | wide | legacy | 607.062 | 776.863 | 26.117 | 29.770 |
| 10,000 | wide | tree-sitter | 1216.623 | 2581.110 | 26.602 | 30.305 |
| 10,000 | dense | legacy | 1063.438 | 728.692 | 33.082 | 36.750 |
| 10,000 | dense | tree-sitter | 1460.883 | 3415.386 | 33.629 | 37.250 |
| 10,000 | nodes | legacy | 3224.724 | 1513.893 | 47.980 | 62.398 |
| 10,000 | nodes | tree-sitter | 3989.542 | 4409.208 | 48.816 | 63.148 |

- **Variation between sweeps.** The later sweep was faster on 3 of 18 first builds, 22 of 72 rebuilds, 2 of 36 edits and 3 of 36 deletions. All 54 warm medians were slower, even though an unchanged query skips the new lookup. The two sweeps alone cannot isolate the effect of the index. The historical 2,412.370 ms wide legacy observation at 1,000 files remains in the comparison.
- **Updates.** All 72 edit and deletion checks in the indexed sweep matched fresh rebuilds on normalized SQLite contents and full output of `trace`, `impact` and `find`. The original sweep also passed all 72. Edits and deletions cover 1% and 10% of files. A small change still incurs fact loading, name indexing and SQLite reconciliation.
- **Limits.** These workloads have one C# adapter, many independent SQL files and small result sets. The process peak includes runtime, parsing and storage work. It does not measure the heap of the name index alone. No resource limit was reached. No timing threshold was applied.

## Correctness

The frozen [94 SQL cases](sql-benchmark.md) exercise both readers. Before and after indexing, legacy matched 33 original and 33 newer cases. Tree-sitter matched 46 original spellings and all 47 newer cases. Original case 20 preserves a quoted dot in one identifier. Allowing only that documented spelling difference gives Tree-sitter 94/94. Neither reader lost a previously correct case. Legacy was the default when these measurements were taken.

The [lookup test](../src/graph.rs) compares ordered candidate IDs against the original scan across object kinds, duplicate definitions, short names, quoted dots, escaped brackets, case and misses. In an additional local comparison, each release binary indexed the 94 unchanged SQL inputs together with supporting synthetic declarations and one C# adapter. For each reader, the normalized database and the `trace` and `find` outputs matched across versions. Legacy produced 127 nodes and 130 edges. Tree-sitter produced 130 nodes and 145 edges. These totals include support files. Agreement across versions checks preservation. Extraction errors can still persist.

## Reproduction

Use the [Windows setup and 18 runs](scale-benchmark.md#reproduce) on each version. For the paired test, save your own trusted scan build as `target/release/dominomap-pre-name-index.exe` before building the indexed version as `target/release/dominomap.exe`. The paired mode requires both builds. The benchmark never downloads binaries. The release executables measured on this PC had these SHA-256 digests.

| Build | SHA-256 |
| --- | --- |
| Scan | `87081aeb6d37fc96b9304f6c5e405e794f007137618f8a72d2e3a48fbac387a1` |
| Index | `341588ca042b0954750bdc6e2f175372bbc420709db8ae2b24098c60375e40c2` |

Run each pair in a separate job. For each reader, set aside rounds 0 and 1 for warmup. For each version, average the seventh and eighth sorted observations from rounds 2 through 15. Compare the two medians.

```powershell
foreach ($round in 0..15) {
    $readers = if ($round % 2) { 'tree-sitter', 'legacy' } else { 'legacy', 'tree-sitter' }
    foreach ($reader in $readers) {
        $order = if ($reader -eq $readers[0]) { 'before-first' } else { 'after-first' }
        tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- python -I tools/measure_scale.py $reader 10000 --shape nodes --part $order
        if ($LASTEXITCODE) { throw "Comparison stopped" }
    }
}
```

Run the unchanged-query control with both binaries in place.

```powershell
foreach ($reader in 'legacy', 'tree-sitter') {
    tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- python -I tools/measure_scale.py $reader 10000 --shape nodes --part warm-pair
    if ($LASTEXITCODE) { throw "Warm comparison stopped" }
}
```
