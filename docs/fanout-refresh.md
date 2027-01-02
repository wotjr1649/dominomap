# Refreshing a C# method with 4,872 callers

On 10,000 invented files, a change affecting every call to a shared method took **11.5–16.5% less time** at the median. The new build was faster in 82 of 84 measured refresh pairs. The number of calls that needed a decision stayed the same. The new build skips unrelated destinations and keeps their existing links.

## Refresh results

Each row compares 14 alternating pairs after two warmups. Times are medians in milliseconds. Memory is the highest CLI working set in MiB for each build. SQLite size is the median after the refresh, identical across builds here. See the [full paired observations](fanout-refresh-pairs.csv).

| Change | Before ms | After ms | Time saved | Faster pairs | Peak MiB before → after | SQLite MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Rename one method | 556.9 | 467.3 | 16.1% | 14/14 | 45.9 → 38.3 | 27.82 |
| Delete one method | 518.2 | 458.6 | 11.5% | 14/14 | 45.9 → 38.5 | 27.82 |
| Change `int` to `bool` | 548.3 | 457.9 | 16.5% | 14/14 | 45.8 → 38.4 | 27.80 |
| Redirect to a surviving `long` overload | 509.9 | 451.1 | 11.5% | 14/14 | 46.0 → 38.4 | 27.75 |
| Edit 1% of files | 676.2 | 584.6 | 13.6% | 13/14 | 43.9 → 37.2 | 26.99 |
| Delete 1% of files | 577.0 | 508.1 | 12.0% | 13/14 | 42.8 → 36.3 | 26.79 |

The first four cases change one file. Each caller uses its own worker, the common method and an unchanged sibling on the same line. The first three changes leave a gap at every affected call. The fourth changes the exact `int` overload to `bool` and leaves `long` available. All 4,872 calls move to that surviving candidate. The last two cases repeat the [previous batch workload](method-refresh.md) with the shared file and 99 workers changed together. Those callers have a worker call and one common call. Compare paired versions within each row. Machine load and input shapes differ across experiments.

The [smaller sweeps](fanout-refresh-scale.csv) used one pair per transition. With 100 files and 46 callers the new build was faster in three cases. With 1,000 files and 485 callers it was faster in five. The 1,000-file batch edit went from 84.4 to 95.5 ms. Some 100-file runs varied by over 100 ms. These single observations do not establish a speedup on small inputs.

## Initial analysis and storage

Each initial analysis uses a new database. A faster median here does not imply a repeatable benefit. Exactly 21 of 42 pairs favored the new build. The overload fixture took 2.9% longer at the median. Peak working set increased by at most 0.31 MiB across the three fixtures. Both builds used exactly the same database bytes for each paired initial analysis and refresh, including the smaller sweeps.

| Initial fixture | Before ms | After ms | Change in time | Faster pairs | Peak MiB before → after | SQLite MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Shared method and stable sibling | 2,527.6 | 2,441.9 | −3.4% | 10/14 | 93.4 → 93.7 | 27.14 |
| Shared overloads and stable sibling | 2,119.4 | 2,179.9 | +2.9% | 6/14 | 93.4 → 93.6 | 27.12 |
| Previous batch fixture | 2,214.5 | 2,205.0 | −0.4% | 5/14 | 88.2 → 88.5 | 26.14 |

## Where the work went

A separate instrumented release run used the 10,000-file shared-service generator with a zero-argument common method, one helper call inside that method and one unrelated worker per caller. The probe first changed the helper call, then renamed the common method, restored it and finally deleted its file. The counts below describe the partial graph during the rename. They exclude existing links kept in SQLite.

| Work per rename | Before | After |
| --- | ---: | ---: |
| Class entries loaded into the graph | 9,745 | 4,873 |
| Writable class entries | 4,873 | 4,873 |
| Edges generated for reconciliation | 9,745 | 4,873 |
| Common calls needing a decision | 4,872 | 4,872 |
| Ordinary selections for those calls | 4,872 | 250 |

The 250 distinct project lookups covered every caller. The other 4,872 worker destinations stayed in the index. For the file deletion, class entries fell from 9,744 to 4,872. Body-only changes still loaded one class. These counts isolate the change in work. In the baseline rename probe, class loading took 58 ms and SQLite reconciliation took 52 ms. Scanning files already took 120 ms. Probe runs were separate and had different file I/O times, so the paired uninstrumented measurements above are the basis for time comparisons.

## Call selection

The [method plan](method-refresh.md#method-selection) compares old and new declarations. For eligible file deletions it takes the removed groups and projects from the prior snapshot. Edited files still use method-level reconciliation. Partial types, inheritance, WCF, UI effects, project changes or other unsupported shapes retain the broader plan.

1. Look up possible receiver types and called names in the existing method summaries. Check project visibility, including the former owner of a deleted declaration. A failed lookup in the previous graph can become a valid call.
2. For unchanged simple callers, load saved C# facts and keep only the receiver dependencies that an affected call can reach by any name that its lookup tries. This includes competing declarations that the edit did not touch. Keep the caller's complete call sequence so earlier row additions still supply evidence. Affected methods can contain calls to several other classes.
3. Within one refresh, reuse overload selection for an ordinary typed call only when the caller project, qualified receiver, method name, arity and ordered argument types agree. Unknown argument types remain unknown. Preserve local precedence, compatibility checks and ties. Create each occurrence's reason, flow, confidence and coordinates from its own facts. Constructors, base calls, proxies and dialog handling bypass this cache.
4. For untouched siblings, preserve SQLite rows by matching the caller, line and complete stored context prefix, including the occurrence number. This works because the caller file is unchanged and the method has a single declaration. Reconcile changed destinations and gaps with their original multiplicities in the same transaction. Reuse a prepared deletion statement. Match declarations in ID order against borrowed graph keys. A declaration's recorded slot avoids repeated scans of its namesakes.

The index format and command interface stay the same. [CodeGraph's schema](https://github.com/colbymchenry/codegraph/blob/main/src/db/schema.sql) provides a useful comparison. It indexes both edge directions and retains failed references for retry by name. In dominomap, existing method summaries cover unresolved sites and the file facts supply their argument types and evidence. This implementation adds no persistent site index.

### Cost and limits

Let `A` count affected call occurrences and `G` their distinct ordinary lookup keys. If `k(g)` candidates share the name of key `g` and `p(g)` bounds the cost of checking one candidate, the cache reduces repeated selection to at most one pass per key, with bounded additional passes for ranking. Under expected constant-time hash lookup, selection costs `O(sum_g k(g) p(g))` plus key construction and hashing for every occurrence. With `E` emitted edges, materializing results still takes at least `Ω(A + E)` work when all sites change. The cache lives only for the current graph and holds one key and the winning candidate references per group.

This bound describes selection alone. Every query still reads and hashes all eligible files. Refresh reads the saved summaries, decodes the affected caller files, scans stored nodes and checks outgoing edges for dirty methods. For each such method, sibling preservation can check up to the number of skipped calls per prior edge. Duplicate nodes with identical display identities can require scanning their group for an unused slot. Long evidence strings, many overloads, large caller bodies and file I/O can dominate. These measurements apply to these fixtures and this machine.

## Equivalence checks

The harness compares both initial graphs. For every measured refresh it checks the complete normalized graph and the `trace` output against an independent fresh index of the changed input. The comparison preserves duplicates, missing destinations, confidence, row flow, source coordinates, reasons, content facts and search spans. It also checks integrity and foreign keys. SQLite IDs and page layout can vary. The four summary tables on the new build must match a fresh analysis. The first pair of each refresh run also checks `impact` and `find`. The single-method cases check the exact changed caller population and all unrelated edges. [Integration tests](../tests/fanout_refresh.rs) cover opposite branch conditions, alternatives appearing or disappearing, a local declaration hiding another project and retention of sibling row IDs.

Both parsers retained all of their previously correct answers on the [94 SQL cases](sql-benchmark.md). Tree-sitter scored 94/94 by identifier semantics and 93/94 using the historical text. Original case 20 flattens the quoted dot in `dbo.[Item.History]`. The legacy parser retained 66/94. With invented supporting declarations and a C# adapter, each parser also produced identical normalized graphs and identical `trace` and `find` output before and after the change. The legacy graph had 127 nodes and 130 edges. Tree-sitter had 130 nodes and 145 edges.

## How to reproduce

Run on Windows with Python 3.14, Rust 1.100.1, a C compiler and the locked dependencies available offline. These measurements used an Intel Core Ultra 9 285H, Windows build 26300 and release builds on 2027-01-01. The [benchmark](../tools/measure_fanout.py) generates invented sources under a temporary directory inside `target`. It expects the saved [method-level executable](method-refresh.md) at `target/release/dominomap-pre-fanout.exe`. The two measured SHA-256 digests identify the exact builds used here.

| Build | SHA-256 |
| --- | --- |
| Before | `1ad585263f3ff7366263399b6fe137e2ccdabfe43aa7201a325479b57283eeff` |
| After | `b002f12f3dcb266e7cdfe2c4461068c880b34d9c496efccef7529da738db2223` |

```powershell
tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- cargo build --release --locked --offline -j 1 --bin dominomap
if ($LASTEXITCODE) { throw "Build stopped" }
function Invoke-FanoutMeasurement {
    tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- python -I tools/measure_fanout.py @args
    if ($LASTEXITCODE) { throw "Measurement stopped" }
}

$cases = [ordered]@{
    fanout = 'rename','method-delete','signature'
    overload = 'redirect'
    hub = 'edit','delete'
}
foreach ($count in 100, 1000, 10000) {
    foreach ($shape in $cases.Keys) {
        foreach ($state in $cases[$shape]) {
            if ($count -lt 10000) {
                Invoke-FanoutMeasurement $count --shape $shape --state $state --single
            } else {
                Invoke-FanoutMeasurement $count --shape $shape --state $state
            }
        }
    }
}
foreach ($shape in $cases.Keys) {
    foreach ($start in 0, 8) {
        Invoke-FanoutMeasurement 10000 --shape $shape --state initial --start-round $start --end-round ($start + 8)
    }
}
```

Each command ran sequentially under a 120-second, 2 GiB and 50% CPU limit. The range arguments select global round indices with an exclusive end. The first two rounds are warmups. The order alternates between before-first and after-first, with seven measured pairs in each order. For initial analyses each process creates a new SQLite file. Operating system caches are uncontrolled. Each timed refresh starts from a separate copy of that version's initial index. Fixture generation, copying and comparison run outside the timed interval. Timings cover the complete `trace --details` process, including startup, reading, hashing, SQLite, graph work and output. Peak working set covers the CLI process only.
