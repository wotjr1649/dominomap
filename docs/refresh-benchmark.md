# Refresh performance on Windows

With Tree-sitter, median query times fell by 55–61% for unchanged sources and about 66% for changes to 100 files in the 10,000-file synthetic workload below. Peak working set for the edit fell from 46.8 to 10.3 MiB. Unchanged queries used slightly more memory. These results describe one machine and a SQL-heavy project with small query outputs. They do not predict other repositories, C#-heavy edits or cold filesystem performance.

## Paired results

Measured on 2027-01-01 on Windows build 26300, Intel Core Ultra 9 285H, Rust 1.100.1, release mode. The [workload](scale-benchmark.md#experiment-design) comprises one C# adapter, an anchor SQL file and 9,998 generated SQL files, with 40,007 nodes and 39,999 edges initially. Each pair uses identical inputs and the same explicit SQL parser. Tree-sitter is now the default. Legacy is available with `--sql-parser legacy`.

Each row reports 14 measured pairs after two warmups. Each build went first seven times. Times include process startup, full file reads, parsing any changes, graph and SQLite work, and output. The saving is one minus the ratio of the two medians. Peaks are the largest CLI process working sets across measured samples. The [160 pair records](refresh-pairs.csv) include all warmups and the first version in each round. All 140 measured pairs were faster with the new build.

| Reader | Operation | Before ms | After ms | Saving | Faster pairs | Before MiB | After MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| tree-sitter | trace | 420.312 | 168.879 | 59.8% | 14/14 | 8.332 | 8.410 |
| tree-sitter | impact | 396.878 | 156.739 | 60.5% | 14/14 | 8.324 | 8.410 |
| tree-sitter | find | 389.555 | 173.936 | 55.4% | 14/14 | 9.559 | 10.070 |
| tree-sitter | edit-1 | 570.429 | 190.072 | 66.7% | 14/14 | 46.777 | 10.266 |
| tree-sitter | delete-1 | 569.397 | 194.100 | 65.9% | 14/14 | 45.898 | 9.117 |
| legacy | trace | 318.865 | 156.713 | 50.9% | 14/14 | 8.348 | 8.449 |
| legacy | impact | 360.133 | 155.781 | 56.7% | 14/14 | 8.316 | 8.461 |
| legacy | find | 357.707 | 169.493 | 52.6% | 14/14 | 9.551 | 10.027 |
| legacy | edit-1 | 532.326 | 179.142 | 66.3% | 14/14 | 46.820 | 9.883 |
| legacy | delete-1 | 544.822 | 183.480 | 66.3% | 14/14 | 45.898 | 9.070 |

- **Unchanged sources.** Both binaries used the same saved database. Output had to match the prior build byte for byte. Each command's series left the normalized database unchanged.
- **Edit and delete.** The harness retargeted reads in 100 files with no change in file size. It then deleted 100 different files from that edited snapshot. Each timed `trace` started with a separate copy of the same prior database for the transition. Every result matched a clean build from the earlier executable, including the full trace and normalized database. Setup, copies and checks were outside the timer. Filesystem caches stayed enabled.
- **Scope.** No resource limit was reached. These comparisons isolate the combined changes to file reads, query reuse and refresh work. The design retains a complete content hash check. It does not rely on the timestamp or assume the remaining work is proportional to the number of edits.

## Where time went

A separate diagnostic release build timed the earlier code on the `nodes` shape with Tree-sitter. It has 10,000 files, 40,007 nodes and 39,999 edges. Phase times below are in milliseconds. They come from internal elapsed timers, with three recorded unchanged runs after one warmup and a single edit and deletion. The read and hash columns are subsets of the file loop. The columns exclude startup and some cleanup and need not add up to CLI time. Instrumentation itself adds overhead.

| Query | Discovery and prior paths | File loop | Read | Hash | Decode and assemble | Graph | SQLite sync | Query and commit |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Trace | 21.9 | 383.9 | 368.5 | 7.2 | — | — | — | 5.6 |
| Impact | 21.7 | 470.4 | 452.7 | 8.3 | — | — | — | 4.4 |
| Find | 23.6 | 737.5 | 559.8 | 10.2 | — | — | — | 29.4 |
| Edit 1% | 26.0 | 563.6 | 503.7 | 9.2 | 85.0 | 94.3 | 99.2 | 20.4 |
| Delete 1% | 24.3 | 423.3 | 402.5 | 7.9 | 81.5 | 89.8 | 108.2 | 21.2 |

The unchanged path already skipped graph construction. Reading files dominated hashing. Every unchanged `find` also prepared the same SQLite span lookup for each file. The new code reuses the statement and decodes spans directly from the row. The [partial refresh](sql-analysis.md#partial-sql-refresh) still scans declarations. It saves decoding unrelated fact blobs and materializing unrelated nodes and links. It falls back to the full comparison when new names or other changes may alter bindings.

### One reader versus two

This section records the two-reader version. A [later change](scan-refresh.md) reads and hashes on up to eight threads.

Two temporary builds isolated reader count on this fixture. Each comparison used one shared database, alternating order, two warmup pairs and 14 measured pairs. Within each row the two builds differed only in whether a helper read files. The rows came from separate runs. The first prototype waited for each file handoff and did not improve trace or impact. The selected version queues at most eight 8 KiB prefixes and finishes large reads on the caller. The configured job limits were the same throughout.

| Handoff | Readers | Trace median ms | Impact median ms | Find median ms |
| --- | ---: | ---: | ---: | ---: |
| Per file | 1 | 244.936 | 230.504 | 294.689 |
| Per file | 2 | 252.130 | 251.844 | 293.578 |
| Bounded queue | 1 | 292.265 | 276.290 | 345.262 |
| Bounded queue | 2 | 149.391 | 163.886 | 177.019 |

## Scale sweep and correctness

The [216 comparisons](refresh-scale.csv) cover both SQL readers, the [four workload shapes](scale-benchmark.md#experiment-design), and sizes of 100, 1,000 and 10,000 files. The 100-file run uses the standard shape only. The previous column comes from the indexed build in the [earlier sweep](sql-index-scale.csv). The two sweeps took place at different times on the same PC. Their counts below describe observations. Use the interleaved pairs above to estimate the effect on the largest declaration-heavy workload.

| Operation | Current build faster | Comparisons | Samples per version per comparison |
| --- | ---: | ---: | ---: |
| Initial trace | 13 | 18 | 1 |
| Unchanged trace | 14 | 18 | 14 |
| Unchanged impact | 17 | 18 | 14 |
| Unchanged find | 16 | 18 | 14 |
| Edit 1% | 16 | 18 | 1 |
| Delete 1% | 15 | 18 | 1 |
| Edit 10% | 16 | 18 | 1 |
| Delete 10% | 15 | 18 | 1 |
| Clean rebuild after a change | 56 | 72 | 1 |

All 72 changed states matched new databases, including file keys, facts, spans, node identities, edge multiplicity, unresolved targets, confidence, reasons, row flow and the three command outputs. The largest recorded CLI peak across the new sweep was 63.973 MiB, during the initial Tree-sitter build. In five 1,000-file observations, updating in place took longer than rebuilding. The largest was a Tree-sitter 1% edit on the wide shape at 1,524.892 ms against 368.449 ms for rebuilding. All observations are included. No separate timing gate applies.

Both readers retained their [94-case scores](sql-benchmark.md). Tree-sitter scored 93 by spelling and 94 by meaning. The difference is original case 20, a quoted dot in a table name. Legacy retained 66 by both rules. A separate comparison of the two builds on all 94 SQL files together with supporting synthetic declarations and an adapter also matched normalized databases and the trace and find outputs for each reader.

The [regression tests](../tests/dynamic.rs) include removal of one of two candidates, reuse of a shared content blob, a same-size edit with a preserved timestamp, recovery of an unresolved reference and ties after a late file addition. The [reader switch tests](../tests/parser_switch.rs) cover SQL-only invalidation and transaction rollback. Tree-sitter is now the default for all three commands. To use the earlier reader, specify `--sql-parser legacy`.

## Reproduce on Windows

Use the [scale experiment setup](scale-benchmark.md#reproduce) and the [current harness](../tools/measure_scale.py). Save a trusted release build from the SQL name indexing step at `target/release/dominomap-pre-refresh.exe`. Build the current release at `target/release/dominomap.exe`. Both binaries receive the same explicit SQL reader, even though the default changed. The measured binaries had these SHA-256 digests.

| Version | SHA-256 |
| --- | --- |
| Before | `341588ca042b0954750bdc6e2f175372bbc420709db8ae2b24098c60375e40c2` |
| After | `f6dd53fb049bc9cdef17e0575238b0ac5a7e97d97c58485ffe7941984ccf92f4` |

The [original sweep commands](scale-benchmark.md#reproduce) exercise all 18 configurations. For paired measurements use PowerShell 7 and Python 3.14. Each invocation runs one job with a 120-second deadline, 2 GiB memory cap and 50% CPU cap. Run one at a time. The script creates local synthetic files and disposable databases.

```powershell
foreach ($reader in 'tree-sitter', 'legacy') {
    tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- python -I tools/measure_scale.py $reader 10000 --shape nodes --part refresh-warm
    if ($LASTEXITCODE) { throw "Unchanged query comparison stopped" }
    foreach ($start in 0, 8) {
        $end = $start + 8
        tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- python -I tools/measure_scale.py $reader 10000 --shape nodes --part refresh-changes --start-round $start --end-round $end
        if ($LASTEXITCODE) { throw "Change comparison stopped" }
    }
}
```

Group JSON rows by reader, state, command and version. Skip rounds 0 and 1 for medians and peaks. Average the seventh and eighth sorted times. For the changed states concatenate rounds 0–7 and 8–15 before summarizing. The round boundaries affect setup, which is outside the timer.
