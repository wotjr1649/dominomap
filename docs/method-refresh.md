# C# method refresh under high fan-out

This report compares class selection with the first method-based implementation. The [follow-up comparison](fanout-refresh.md) covers individual call sites in unchanged callers.

In a 10,000-file synthetic workload, editing the body of a method with 4,872 callers cut median refresh time by **33%**. Changing just one of 64 shared methods saved **34–37%**. The same build took **4–6% longer** on the two batches that invalidated all 4,872 shared calls. Method selection helps when many existing bindings can be reused. It adds work when few links can be retained.

## Paired refresh results

Each row gives the previous [class-level build](class-refresh.md) and the final method-level build. Each version ran first seven times across 14 measured pairs after two warmups. The change column compares the two medians. Negative values mean shorter times. The next column counts pairs where the final build was faster. Memory is the largest CLI working set in MiB over those 14 samples.

| Shape | Change | Before ms | After ms | Time change | Faster pairs | Before MiB | After MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| hub | body | 314.6 | 211.0 | −32.9% | 14/14 | 41.8 | 25.8 |
| split | body | 320.0 | 201.7 | −37.0% | 14/14 | 43.2 | 25.7 |
| split | rename | 332.1 | 216.8 | −34.7% | 14/14 | 43.3 | 25.9 |
| split | signature | 321.2 | 211.2 | −34.2% | 14/14 | 43.2 | 25.9 |
| split | method-delete | 327.1 | 215.8 | −34.0% | 14/14 | 43.1 | 25.7 |
| single | edit | 222.4 | 237.8 | +6.9% | 3/14 | 23.6 | 25.0 |
| single | delete | 202.4 | 218.9 | +8.2% | 4/14 | 23.0 | 24.3 |
| connected | edit | 256.7 | 254.8 | −0.7% | 6/14 | 24.1 | 25.5 |
| connected | delete | 232.4 | 249.9 | +7.6% | 3/14 | 23.3 | 24.5 |
| connected | reference | 214.1 | 218.1 | +1.9% | 4/14 | 24.1 | 25.5 |
| hub | edit | 369.9 | 390.9 | +5.7% | 4/14 | 42.2 | 43.8 |
| hub | delete | 355.3 | 369.3 | +4.0% | 5/14 | 40.9 | 42.8 |

All 70 measured pairs in the first five rows favored the new build. The other seven cases include bulk worker changes, a project reference edit and two transitions that invalidate every shared call. Their results were mixed. The small shift in the connected worker edit was inconsistent across pairs. See the [full paired data](method-refresh-pairs.csv) for timings, working sets, database sizes and caller counts.

Every changed state in the [100 and 1,000 file sweeps](method-refresh-scale.csv) matched a clean reconstruction. The new build was faster in 9 of 12 single observations at 100 files and 8 of 12 at 1,000 files. The larger suite used the same 12 transitions with repeats and a clean comparison for every sample. These results are specific to the synthetic inputs and measurement environment.

## Initial builds and disk cost

These trials create a new SQLite file on every run. Each shape has its own 14 measured pairs after two warmups. File sizes below are medians. They include the new call summary, its keys and SQLite page overhead.

| Shape | Before ms | After ms | Time change | Before peak MiB | After peak MiB | Before DB MiB | After DB MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| single | 2261.8 | 2374.3 | +5.0% | 85.4 | 85.5 | 21.36 | 22.55 |
| connected | 2316.1 | 2794.4 | +20.6% | 85.2 | 84.9 | 21.41 | 22.56 |
| hub | 2204.8 | 2461.5 | +11.6% | 88.2 | 88.3 | 24.74 | 26.14 |
| split | 5613.9 | 4775.2 | −14.9% | 90.0 | 90.1 | 24.92 | 26.34 |

The final build used **1.16–1.42 MiB more disk space**. Initial analysis took longer in three of four layouts. The split layout had unusually wide ranges, 2.97–7.34 seconds before and 2.88–6.89 seconds after. Its apparent improvement held in only eight of 14 pairs. There is no evidence here for a general initial-build speedup. The OS filesystem cache was left intact. No job reached its resource limit.

## Workloads and checks

The [harness](../tools/measure_methods.py) uses synthetic source files and a stable WinForms-to-SQL probe on Windows. It explicitly selects Tree-sitter for both builds. Every scenario starts from a newly generated input directory. The file counts include project manifests, C# files and one SQL file.

| Shape | 10,000-file layout | Changes measured |
| --- | --- | --- |
| Single | One SDK project | Retarget calls in 100 worker files or delete 100 workers |
| Connected | 251 projects in a direct-reference chain | The same worker transitions, plus a separate direct reference change that turns one target into two candidates |
| Hub | 252 projects with 4,872 callers of one shared method | Edit only the shared body. Separately, replace the shared method and edit 99 workers, or delete the shared file and 99 workers |
| Split | 252 projects with the same 4,872 calls distributed over 64 methods | Change only the first method's body, name, parameter type or presence. Keep the class and every sibling declaration on its original line |

The worker edit and delete batches use 1% of the total file count. A method body changes which private helper the method calls. All incoming links must stay identical. In the split fixture, a rename, parameter change from `int` to `bool`, or removal invalidates 77 callers. The other 4,795 edges to sibling methods must stay identical. The harness verifies the affected callers by name and failure reason. The two whole-hub batches affect all 4,872 shared-method calls.

Each timed refresh uses a copy of the appropriate build's original index. Input generation, copying and validation are outside the timer. Time includes process startup, file reads, hashing, extraction, graph work, SQLite and `trace --details` output. Both versions must match the same clean reconstruction on complete trace output and normalized database contents, including paths, hashes, serialized facts, spans, node identities, link multiplicity, destinations, evidence, confidence and row flow. The new build's four C# summary tables must also match the rebuilt cache. The small sweeps and first pair of each large refresh series additionally compare `impact` and `find`. Each initial-build pair checks its trace and normalized graph.

No filesystem cache flush was attempted. Peak memory is the highest Windows CLI working set among the measured processes for that case. It excludes Python and differs from the job's committed-memory cap. Database sizes are the main file size after the process exits. No timing threshold was applied.

## Regression checks

Both SQL readers retained every previously correct case in the [frozen 94-case suite](sql-benchmark.md). Tree-sitter matched 93 original spellings and all 94 meanings. The only spelling exception is a quoted dot in original case 20. Legacy matched 66 cases by either measure. A separate comparison of both sets together with supporting synthetic declarations and an adapter yielded identical normalized databases and trace and find outputs before and after for each reader.

The [method integration tests](../tests/method_refresh.rs) also guard incoming and sibling edges against deletion, test overload relabeling and recovery of missing calls, and check automatic summary backfill. The unit tests verify selection within a declaration group and exclusion of type comments from the new call summary.

## Why the scope matters

A diagnostic release build traced a single-file edit in a separate 10,000-file fixture. Its shared class has a public method used at 4,872 sites and two private helpers. The first edit changes which helper the public method calls. The second renames the public method. The declaration lines stay fixed.

| Earlier class-based implementation | File phase ms | Group checks ms | Class selection ms | Load and merge ms | Resolve ms | SQLite sync ms | Classes loaded | Classes selected for writes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Body | 139.1 | 27.7 | 13.9 | 95.9 | 38.6 | 50.6 | 9,745 | 4,873 |
| Rename | 138.9 | 29.9 | 15.0 | 87.9 | 27.9 | 53.0 | 9,745 | 4,873 |

The earlier build treated both transitions alike. The first method-based build loaded one class for the body edit, and 9,745 for the rename. In the second case the callers really lost their destinations. The diagnostic used separate temporary builds with internal timers, one observation per state. Use the interleaved measurements for elapsed-time comparisons.

### Initial implementation

In the first 14-pair run, the body edit with 4,872 callers fell from 425.6 to 260.0 ms, while the widespread rename case rose from 390.3 to 494.0 ms. Single-project edits rose from 252.7 to 332.1 ms and even single-project file deletion, which bypasses method selection, rose from 218.2 to 257.2 ms.

The initial implementation joined four SQLite summary tables by content hash. A separate read-only SQLite probe over a generated 10,000-file database showed one scan and three indexed lookups per row. Six recorded fetches after two warmups gave medians of 17.9 ms for the previous three-way query, 39.9 ms for the four-way query and 22.0 ms for sequential reads of the four tables. Those Python measurements exclude Rust decoding, selection and query output. They identify a source of overhead without accounting for every timing difference.

The final version keeps the original three-table lookup and reads the new call summaries in one sequential pass. It holds the encoded entries temporarily and decodes the ones needed for declaration changes. It no longer probes the new table once per cached file and again per candidate caller. This change adds no persistent fields. In the separate final comparison, the widespread edit slowdown fell from 26.6% to 5.7%, and the corresponding deletion slowdown fell from 13.1% to 4.0%. The [first implementation's measurements](method-refresh-trial.csv) are separate from the final results. Each comparison used its own interleaved baseline, so the size of this difference cannot be attributed solely to the query change.

## Method selection

[The planner](../src/index/managed/methods.rs) starts with the [class-level selection](class-refresh.md#class-selection). All eligible files are still read and hashed. The project and class summaries are still consulted. The improvement comes from reducing the set of callers whose bodies, links and evidence must be reconstructed.

1. For edits to existing C# paths, compare the previous and current extracted facts. For ordinary classes with unchanged fields, group declarations by name. Compare the declaration site, parameter types and names, inheritance flag and overload order. Method slots are meaningful only within the class in that content version.
2. If the declaration group is unchanged, compare its extracted calls, effects and evidence. Recompute outgoing links for methods whose facts differ. Their unchanged callers still refer to the same node. A text edit that moves sibling declaration lines can require additional work.
3. For an added, removed, moved or changed declaration, collect the affected names and declaring projects. Recheck all surviving overloads in each changed group. Even a surviving method can get a different label when its overload count changes. Consult the current method call summaries of potential callers for both old and new names. Use the existing resolver for scope, parameter compatibility, overload ranking and confidence.
4. Keep all declarations of a selected class available for matching and removal. A method outside the write set keeps its outgoing edges. A file with a removed method still needs identity reconciliation even if no surviving body changed. Compute the read-only dependency set after narrowing the write set.

### Coverage and fallback

The narrower pass requires stable file and class ownership. It leaves the class plan in place for project edits, file deletions and changes that cannot be attributed to independent method slots. Examples include split classes, inheritance, WCF contracts, constructor setup, button and command bindings, dialog calls, side effects with separate evidence nodes and ambiguous identities. One unsupported edited file is enough to preserve the wider plan for that edit batch. Unsupported callers of a changed declaration keep their class-level checks. Wider project and full rebuild rules still apply.

SQLite stores one `csharp_method_calls` record per C# content hash. For a supported class the entry lists distinct receiver types and method names per method in declaration order, including calls with no previous destination. This summary contains no argument values, bodies or source text. A null payload indicates that this filter cannot be used. Keys containing comment syntax are excluded from this new summary. Missing summaries in older databases are filled from existing facts in the same transaction. That first refresh may decode many files. Steady-state timings start with an index already prepared by each version.

### Correctness and cost

Assume a stable input snapshot, complete class invalidation, deterministic extraction and matching content keys. An unchanged declaration with unchanged lookup context has the same incoming destinations and overload labels. A changed candidate must share a receiver type and called name with an affected ordinary call. The planner checks them before resolving that call again, including cases previously recorded as missing. If the method-level preconditions fail, the broader plan remains responsible for resolution. These arguments depend on the current C# binding rules.

Let `F` be selected files, `M` method declarations in edited files, `B` their decoded fact bytes, `C` the call summary entries examined and `V` the total visibility checks. Assuming bounded identifier lengths, expected constant-time hash lookups and linear decoding, the extra comparison and selection work is bounded by `O(F + B + M log(2+M) + C + V)`, plus per-class and per-method entries in the summaries and SQLite lookup costs. Name grouping uses ordered maps. A name can require checking several declaring projects. Unchanged declarations skip the caller summary pass. Storage grows with the serialized names, types and slot counts per distinct content, plus SQLite indexes and pages.

Add the existing file, project, class and node scans and resolution of selected calls. The selector can read an entire edited class to discover that just one method changed. It does not parse only the changed method. A change affecting all callers can still require processing all their call sites.

## Reproduce

Measured on 2027-01-01 with Windows build 26300, Intel Core Ultra 9 285H, Rust 1.100.1 and Python 3.14. Use PowerShell 7, the locked dependencies and a C compiler. Save a trusted [class-based release](class-refresh.md) as `target/release/dominomap-pre-method-refresh.exe`. The measured executables had these SHA-256 digests.

| Version | SHA-256 |
| --- | --- |
| Class | `0091f0934f2d4e01b00691a538446f2c8505f125a25d14ab0912ac128bbe9896` |
| Method | `1ad585263f3ff7366263399b6fe137e2ccdabfe43aa7201a325479b57283eeff` |

```powershell
tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- cargo build --locked --release --offline -j 1 --bin dominomap
if ($LASTEXITCODE) { throw "Build stopped" }
function Invoke-MethodMeasurement {
    tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- python -I tools/measure_methods.py @args
    if ($LASTEXITCODE) { throw "Measurement stopped" }
}

$cases = [ordered]@{
    hub = 'body','edit','delete'
    split = 'body','rename','signature','method-delete'
    single = 'edit','delete'
    connected = 'edit','delete','reference'
}
foreach ($size in 100,1000,10000) {
    foreach ($shape in $cases.Keys) {
        foreach ($state in $cases[$shape]) {
            $options = @($size, '--shape', $shape, '--state', $state)
            if ($size -lt 10000) { $options += '--single' }
            Invoke-MethodMeasurement @options
        }
    }
}
foreach ($shape in 'single','connected','hub','split') {
    foreach ($start in 0,8) {
        $end = $start + 8
        Invoke-MethodMeasurement 10000 --shape $shape --state initial --start-round $start --end-round $end
    }
}
```

The recorded run grouped the same update scenarios in a different order. Run one job at a time with a 120-second deadline, a 2 GiB memory cap and a 50% CPU cap. Combine the two initial-build ranges before excluding rounds 0 and 1. Exclude separately recorded fresh checks from the paired statistics. Average sorted samples seven and eight for each shape, state and version.
