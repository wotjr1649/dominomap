# Scale experiment on Windows before SQL name indexing

This page preserves the original scan-based measurements. See the [SQL name index comparison](sql-index-benchmark.md) for the current implementation and paired runs.

All 72 comparisons between incremental and rebuilt indexes agreed on normalized SQLite contents and on the three query outputs. This experiment exercised both SQL readers over 18 configurations. No run reached the configured resource limits. There was no separate latency threshold for the scale experiment. The benchmark passed the reader explicitly. Legacy was the default at the time.

The [216 measurement records](scale-results.csv) include source bytes, scanned files, nodes, edges, time, process peak working set and check status. The [harness](../tools/measure_scale.py) uses only generated inputs and the [synthetic C# adapter](../tests/fixtures/dynamic/StockLookup.cs). The [SQL reader benchmark](sql-benchmark.md) measures extraction separately.

## Experiment design

Measured on 2027-01-01 on Windows build 26300, Intel Core Ultra 9 285H, Rust 1.100.1, release build, Python 3.14. Run one configuration at a time. Each configuration ran in its own job with a 120-second deadline, 2 GiB committed-memory limit and 50% CPU cap. Each CLI call ran in a separate process inside that job.

For a requested file count `F`, one C# file provides a button and adapter. One SQL file declares nine tables and a procedure that reads an anchor table and calls two generated procedures. The other `F − 2` SQL files have unique identities. Their procedure names and table references are deterministic. One affected procedure is edited and another is deleted on the paths reached from the button. The anchor table and button remain available for reverse traversal and search. The output is deliberately small while the index grows.

| Shape | Bytes per generated file | Procedures per file | Table references per procedure | Purpose |
| --- | ---: | ---: | ---: | --- |
| standard | 512 | 1 | 1 | File count sweep |
| wide | 4,096 | 1 | 1 | Add whitespace to isolate byte scanning with fixed syntax |
| dense | 512 | 1 | 4 | More edges for the same bytes and node count |
| nodes | 512 | 4 | 1 | More declarations at the same bytes and edge count as dense |

All shapes use trailing spaces to fix file size. The wide shape measures extra input bytes with low token density. Its behavior cannot predict the cost of an equally large file full of expressions. Increasing node count also changes statement and declaration structure. This comparison cannot isolate every source of parser work.

### Measurement and equality rules

1. Create a fresh input directory and database location. Measure the first `trace`, including process startup, file reads, parsing, graph resolution, SQLite creation and output. Input generation is outside the timer.
2. Run each of `trace`, `impact` and `find` with `--details` twice for warmup and 14 more times. Report the mean of sorted samples seven and eight. Check the full output is stable and that the saved graph is unchanged. These calls still read and hash all eligible source files.
3. Edit 1% of the original file count by retargeting references without changing file size. Measure the first trace and compare to a new index of that snapshot. Delete a disjoint 1% of the original files from the edited snapshot and repeat. Restore and verify the baseline before repeating at 10%. A delete row includes the earlier edits in its source snapshot. Only deletion occurs during that transition.
4. For each of the four changed states compare paths and content keys, serialized facts and search spans, node identities and every edge with both endpoint identities, null targets, source positions, reasons, confidence and row flow. Sorted rows retain multiplicity. The fixture checks uniqueness of node identities, foreign keys and database integrity. Physical row IDs and page layouts are irrelevant. Compare the complete output of all three commands for each matched pair. These comparisons and source mutations are outside the measurement.
5. Read the Windows [process peak working set](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-process_memory_counters) for each CLI process through its retained handle. The warm peak is the maximum across its 14 measured children. Peak working set includes resident pages such as executable code. It excludes the Python driver and differs from the job's committed-memory limit.

## Initial and warm results

Times are milliseconds. Initial is a single observation with a new SQLite file. Warm columns are medians from an existing index. Peak is the largest reported CLI peak in MiB across the twelve rows of each configuration, including rebuilds. No filesystem cache flush was attempted.

| Files | Shape | Reader | Nodes | Edges | Initial | Trace | Impact | Find | Peak MiB |
| ---: | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 100 | standard | legacy | 113 | 105 | 49.561 | 25.408 | 26.704 | 25.906 | 7.418 |
| 100 | standard | tree-sitter | 113 | 105 | 38.741 | 23.894 | 19.294 | 18.518 | 7.980 |
| 1,000 | standard | legacy | 1,013 | 1,005 | 82.370 | 41.434 | 39.672 | 44.175 | 9.172 |
| 1,000 | standard | tree-sitter | 1,013 | 1,005 | 111.130 | 34.721 | 35.128 | 40.781 | 9.656 |
| 1,000 | wide | legacy | 1,013 | 1,005 | 2412.370 | 36.281 | 34.702 | 36.696 | 9.199 |
| 1,000 | wide | tree-sitter | 1,013 | 1,005 | 155.248 | 34.339 | 34.165 | 37.202 | 9.742 |
| 1,000 | dense | legacy | 1,013 | 3,999 | 90.657 | 39.006 | 37.432 | 40.028 | 10.082 |
| 1,000 | dense | tree-sitter | 1,013 | 3,999 | 142.700 | 40.449 | 37.535 | 35.533 | 10.574 |
| 1,000 | nodes | legacy | 4,007 | 3,999 | 119.145 | 37.763 | 37.950 | 41.879 | 12.117 |
| 1,000 | nodes | tree-sitter | 4,007 | 3,999 | 163.256 | 37.441 | 36.195 | 43.041 | 12.570 |
| 10,000 | standard | legacy | 10,013 | 10,005 | 590.659 | 189.058 | 193.020 | 326.506 | 25.926 |
| 10,000 | standard | tree-sitter | 10,013 | 10,005 | 772.191 | 173.438 | 173.543 | 206.782 | 26.637 |
| 10,000 | wide | legacy | 10,013 | 10,005 | 607.062 | 192.953 | 180.578 | 217.818 | 26.117 |
| 10,000 | wide | tree-sitter | 10,013 | 10,005 | 1216.623 | 185.409 | 184.099 | 214.713 | 26.602 |
| 10,000 | dense | legacy | 10,013 | 39,999 | 1063.438 | 176.959 | 171.822 | 209.621 | 33.082 |
| 10,000 | dense | tree-sitter | 10,013 | 39,999 | 1460.883 | 170.476 | 176.262 | 205.284 | 33.629 |
| 10,000 | nodes | legacy | 40,007 | 39,999 | 3224.724 | 184.320 | 174.601 | 219.185 | 47.980 |
| 10,000 | nodes | tree-sitter | 40,007 | 39,999 | 3989.542 | 170.587 | 167.941 | 255.000 | 48.816 |

## Edits and deletions at 10,000 files

Each time is one observation in milliseconds. The ratio is rebuild time divided by update time. A value above one favors the update. The [complete table](scale-results.csv) includes the smaller sizes.

| Shape | Reader | Change | Update ms | Rebuild ms | Ratio | Update MiB | Rebuild MiB |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| standard | legacy | edit 1% | 480.171 | 830.979 | 1.73× | 20.766 | 25.789 |
| standard | legacy | delete 1% | 288.512 | 685.874 | 2.38× | 20.309 | 25.676 |
| standard | legacy | edit 10% | 288.163 | 531.245 | 1.84× | 21.762 | 25.926 |
| standard | legacy | delete 10% | 225.492 | 476.512 | 2.11× | 20.375 | 25.242 |
| standard | tree-sitter | edit 1% | 234.240 | 748.128 | 3.19× | 21.074 | 26.375 |
| standard | tree-sitter | delete 1% | 210.807 | 735.824 | 3.49× | 20.293 | 26.637 |
| standard | tree-sitter | edit 10% | 292.850 | 752.273 | 2.57× | 22.395 | 26.527 |
| standard | tree-sitter | delete 10% | 235.132 | 626.410 | 2.66× | 20.367 | 25.297 |
| wide | legacy | edit 1% | 240.148 | 587.340 | 2.45× | 20.625 | 25.875 |
| wide | legacy | delete 1% | 228.919 | 540.351 | 2.36× | 20.273 | 26.117 |
| wide | legacy | edit 10% | 293.584 | 1949.961 | 6.64× | 21.781 | 26.016 |
| wide | legacy | delete 10% | 254.854 | 526.760 | 2.07× | 20.383 | 25.148 |
| wide | tree-sitter | edit 1% | 233.921 | 1215.892 | 5.20× | 21.078 | 26.602 |
| wide | tree-sitter | delete 1% | 225.088 | 1220.609 | 5.42× | 20.320 | 26.492 |
| wide | tree-sitter | edit 10% | 353.483 | 1171.741 | 3.31× | 22.285 | 26.578 |
| wide | tree-sitter | delete 10% | 240.132 | 1094.036 | 4.56× | 20.375 | 25.434 |
| dense | legacy | edit 1% | 250.381 | 1077.260 | 4.30× | 22.051 | 32.973 |
| dense | legacy | delete 1% | 219.285 | 1022.406 | 4.66× | 21.250 | 33.082 |
| dense | legacy | edit 10% | 338.478 | 1047.233 | 3.09× | 23.062 | 33.059 |
| dense | legacy | delete 10% | 260.928 | 904.310 | 3.47× | 21.418 | 31.926 |
| dense | tree-sitter | edit 1% | 240.034 | 1547.927 | 6.45× | 21.910 | 33.457 |
| dense | tree-sitter | delete 1% | 225.151 | 1524.957 | 6.77× | 21.273 | 33.309 |
| dense | tree-sitter | edit 10% | 389.246 | 1643.291 | 4.22× | 23.324 | 33.629 |
| dense | tree-sitter | delete 10% | 221.664 | 1343.840 | 6.06× | 21.441 | 32.746 |
| nodes | legacy | edit 1% | 302.358 | 3105.030 | 10.27× | 33.035 | 47.898 |
| nodes | legacy | delete 1% | 306.019 | 3458.558 | 11.30× | 32.289 | 47.906 |
| nodes | legacy | edit 10% | 614.947 | 3175.497 | 5.16× | 35.254 | 47.980 |
| nodes | legacy | delete 10% | 318.293 | 3068.331 | 9.64× | 32.852 | 45.367 |
| nodes | tree-sitter | edit 1% | 351.008 | 4356.274 | 12.41× | 32.977 | 48.816 |
| nodes | tree-sitter | delete 1% | 314.416 | 4104.534 | 13.05× | 32.277 | 48.320 |
| nodes | tree-sitter | edit 10% | 800.164 | 4407.657 | 5.51× | 35.367 | 48.680 |
| nodes | tree-sitter | delete 10% | 410.375 | 4519.630 | 11.01× | 32.789 | 45.980 |

## Interpretation against the cost model

- **File count.** The [cost model](sql-analysis.md) includes scanning and hashing all bytes even for an unchanged index. On standard inputs with Tree-sitter, increasing 1,000 to 10,000 files raised warm trace from 34.721 to 173.438 ms and warm find from 40.781 to 206.782 ms. Process startup and fixed work matter at smaller sizes. A tenfold file count need not give a tenfold latency increase.
- **Bytes.** At 10,000 files the wide case increased bytes from 5,120,537 to 40,953,369. The Tree-sitter initial observation rose from 772.191 to 1,216.623 ms. Warm trace moved from 173.438 to 185.409 ms. Fixed file operations, the low token density and filesystem caching limit what this says about throughput.
- **Nodes and edges.** With 10,000 files, moving from standard to dense increased edges from 10,005 to 39,999 while holding nodes at 10,013. Tree-sitter initial latency rose from 772.191 to 1,460.883 ms. At the same 39,999 edges, increasing nodes to 40,007 raised it to 3,989.542 ms. Legacy showed the same direction. The original target resolver scanned the node vector for each dirty SQL reference, so the `R × N` term grew in both steps. These observations are consistent with the bound. They do not prove a quadratic timing law or attribute all latency to this loop.
- **Changes.** All 32 comparisons at 10,000 files favored incremental refresh. In the Tree-sitter nodes configuration, a 1% edit took 351.008 ms versus 4,356.274 ms for rebuilding. A 10% edit took 800.164 ms versus 4,407.657 ms. Refresh still materializes cached facts and reconciles node identities. A small edit ratio does not reduce all work proportionally.
- **Variation.** Across all sizes, 69 of 72 update observations were faster. The exceptions were Tree-sitter standard 100-file 10% deletion (252.139 vs 47.456 ms), legacy standard 1,000-file 10% deletion (210.654 vs 80.868 ms), and legacy wide 1,000-file 1% edit (1,108.090 vs 106.844 ms). The legacy wide initial observation at 1,000 files was also high at 2,412.370 ms. The cause was not established. No observations were discarded.
- **Limits.** The largest observed CLI peak was 48.816 MiB. This is a SQL-heavy, low-fan-out query workload with one C# file. It does not test 10,000 interdependent C# files, every path through a dense graph, every SQL grammar construct, or application-level accuracy. No private evaluation data was used.

## Reproduce

Use PowerShell 7 from the repository root, Windows CPython 3.14, a C compiler and the Rust toolchain. These commands measure the checked-out resolver. Use the scan-based version for the historical baseline. Run each configuration separately under the resource limiter. The harness writes JSON measurement records to stdout and removes its own temporary workspace on normal exit. If the limiter stops a configuration, verify process exit and inspect any partial workspace before retrying. Stop further expansion of the affected series.

```powershell
tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- cargo build --locked --release -j 1 --bin dominomap
if ($LASTEXITCODE) { throw "Build failed" }
foreach ($shape in 'standard', 'wide', 'dense', 'nodes') {
    foreach ($files in 100, 1000, 10000) {
        if ($files -eq 100 -and $shape -ne 'standard') { continue }
        foreach ($reader in 'legacy', 'tree-sitter') {
            tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- python -I tools/measure_scale.py $reader $files --shape $shape
            if ($LASTEXITCODE) { throw "Measurement stopped" }
        }
    }
}
```

Reader order varied between configurations in the recorded run. Times depend on machine load and filesystem state. The output rows are ordered by file count, shape and reader for comparison. No measured speedup is a guarantee for another application.
