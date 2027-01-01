# Class-level refresh in large C# projects

These measurements describe the class-level baseline. The [method refresh comparison](method-refresh.md) covers the current behavior for edits inside a shared class.

In the paired 10,000-file tests, median refresh time fell by **34–39%** for local C# edits and deletions in a single project or a chain of projects. Adding a project reference saved **43%**. Changing a service with 4,872 callers saved just **2%** on edits and **9%** on deletions. Peak working set roughly halved even in that case. Storing declarations increases the database size and adds work during the initial build.

## Paired refresh results

Measured on 2027-01-01 on Windows build 26300, Intel Core Ultra 9 285H, release mode, Rust 1.100.1 and Python 3.14. Each pair ran the previous [project-group implementation](csharp-refresh.md) and the class implementation on the same input. Each version went first seven times after two warmup pairs. Times are the medians of 14 measured runs. Savings compare the two medians. Memory is the maximum child process working set in MiB across measured samples. It excludes Python.

| Shape | Change | Before ms | After ms | Saving | Faster pairs | Before MiB | After MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| single | edit | 405.5 | 252.4 | 37.8% | 14/14 | 83.4 | 23.7 |
| single | delete | 413.7 | 250.4 | 39.5% | 14/14 | 82.4 | 22.9 |
| connected | edit | 431.4 | 286.2 | 33.7% | 14/14 | 83.3 | 24.1 |
| connected | delete | 449.4 | 272.1 | 39.5% | 14/14 | 81.6 | 23.3 |
| connected | reference | 341.4 | 194.7 | 43.0% | 14/14 | 82.7 | 24.2 |
| hub | edit | 397.4 | 389.8 | 1.9% | 11/14 | 86.4 | 42.0 |
| hub | delete | 380.3 | 347.5 | 8.6% | 14/14 | 85.4 | 41.2 |

All seven medians fell. The class version was faster in 95 of 98 measured refresh pairs. The three slower pairs were hub edits. Treat the small median change on that case cautiously. Each hub update still has to recheck thousands of callers. See the [paired observations](class-refresh-pairs.csv) for the full spread, warmups, version order and database sizes.

The [scale sweep](class-refresh-scale.csv) covers 100, 1,000 and 10,000 files. It records both initial builds, both updates and one clean rebuild per scenario. All 21 changes matched clean reconstruction. With only 100 files, four of the seven single observations favored class selection. A single-project deletion took 46.447 ms against 45.731 ms before and 43.444 ms for a full rebuild. No observations were removed. No separate speed gate was applied.

## Initial builds and database size

The same 10,000-file inputs were also indexed from scratch in each round. Size is the median main SQLite file size after the CLI closed the database. Memory is the largest measured working set. The comparison covers both the type relationship and declaration summaries, plus their indexes and SQLite page overhead. These figures do not isolate the cost of method declarations alone.

| Shape | Before ms | After ms | Time increase | Before DB MiB | After DB MiB | Before peak MiB | After peak MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| single | 1165.4 | 1297.6 | 11.3% | 15.80 | 21.36 | 85.4 | 85.6 |
| connected | 1800.3 | 1982.8 | 10.1% | 15.98 | 21.41 | 84.8 | 84.9 |
| hub | 2713.7 | 2856.5 | 5.3% | 19.20 | 24.76 | 88.1 | 88.2 |

All three median initial times increased. The new databases grew by 5.42–5.57 MiB. File caching and machine load can affect elapsed time. These paired results apply to the generated workloads on this PC.

## Method and checks

The [Windows harness](../tools/measure_classes.py) builds two indexes on identical synthetic inputs, applies one change and constructs a third index from scratch. It copies each version's own baseline outside the timer for every refresh. Measured time covers a new CLI process, file checks, parsing, updates, SQLite and the output of `trace --details`. Both releases explicitly select Tree-sitter. The filesystem cache remains enabled.

| Shape | 10,000-file layout | Change |
| --- | --- | --- |
| Single | One SDK project with independent caller and worker pairs | Retarget calls in 100 workers or delete those workers |
| Connected | 251 projects in a chain, with callers and workers across direct references | Retarget or delete 100 workers, or add one direct reference that turns a confirmed destination into two inferred candidates |
| Hub | 252 projects with 4,872 callers of one shared service | Rename or remove the shared method by editing or deleting its file, and edit or delete 99 workers |

The hub case verifies that all 4,872 confirmed calls to the shared method become unresolved. The probe follows one caller and a stable adapter-to-SQL path so output size stays small. The `affected_links` column counts the fixture's probes, including both new reference candidates in the reference case. It is not a count of all changed database rows.

Each paired round checks complete trace output and normalized databases. Normalization retains multiplicity, identities, file hashes, serialized facts, spans, endpoints, evidence, confidence and flow. It excludes physical IDs and page layout. For refreshes, the three new-build C# summary tables must also match the clean index. The scale sweep and the first refresh pair in each series also check `impact` and `find`. The [class scope test](../src/index/managed/classes.rs) checks the difference between read-only and updated classes. The [integration tests](../tests/projects.rs) cover shared targets, split classes, candidate changes, older databases and stable node IDs.

The [SQL cases](sql-benchmark.md) retained the same scores before and after this change. Tree-sitter matched 93 spellings and 94 meanings. Legacy matched 66 on both measures. The quoted dot in original case 20 is the only accepted spelling exception. A separate local comparison of both sets together, with a synthetic adapter and supporting declarations, yielded identical normalized snapshots and trace and find output across versions for each reader.

## Bottleneck diagnosis

In a separate instrumented 10,000-file fixture, a worker only called methods in its own class. A single change had no callers to update outside the file. The project-level build still assembled almost every class. The table reports single observations in milliseconds, excluding startup, query output and final commit. The connected diagnostic used 100 projects. These diagnostic runs differ from the paired worker fixture.

| Layout and operation | File checks | Group selection | Class assembly | Graph | SQLite reconciliation | Classes assembled |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Single edit | 291.6 | 23.4 | 196.9 | 95.3 | 137.1 | 9,999 |
| Single deletion | 272.7 | 24.2 | 193.2 | 82.7 | 143.7 | 9,998 |
| Connected edit | 475.2 | 29.8 | 254.1 | 113.7 | 183.6 | 9,900 |
| Connected deletion | 361.0 | 31.5 | 252.1 | 116.0 | 190.7 | 9,899 |

The first class-based prototype still loaded full bodies for read-only dependencies. A hub edit assembled 9,745 classes. In a separate 14-pair trial the prototype took 562.1 ms against 525.2 ms for a hub edit and 538.2 ms against 426.4 ms for a hub deletion. That regression motivated storing method declarations. Only the final build appears in the tables above. The prototype used different measurement windows, so its times cannot isolate the effect of that change.

## Class selection

[Project grouping](../src/index/managed.rs) still puts an outer bound on the search. Within that group the [class selector](../src/index/managed/classes.rs) identifies a type by project and fully qualified name, with the same spelling rules as [the resolver](../src/graph.rs). It works with file IDs so classes in one file, partial declarations across files and project views of one shared source are refreshed together.

1. Register old and current declarations. For each field type, local receiver, WCF channel and base, collect candidate declarations visible from the source project in either snapshot. A type with no declaration does not connect unrelated users. The lookup considers candidates even for a call that previously had no edge.
2. Start with changed or removed files, ownership changes and differences in candidate visibility. Follow partial declarations and changed base types down to their descendants. Recheck users of changed definitions and the contracts a changed server may implement. A change to a project reference can add or remove a candidate without editing either C# file.
3. Load full facts for the files that need new links. Load only declarations for other required receivers, possible implementations and ancestor types. When A and B use the same service, editing A alone does not make B dirty. Editing the service checks both. A method call into an unchanged class reuses the original target ID and its outgoing edges. Look up all overloads of a requested name, keeping the declaring file and line.
4. Preserve the [existing wider comparisons](csharp-refresh.md) for new paths, mixed SQL changes, resets and changes to the global set of constructor call names. The same applies when a method name appears or disappears and a call uses it on an unknown receiver. Listed base names count as constructed, and changes to constructors that decide [constructor links](specs/overview.md#scope) also compare the full graph. Reuse SQL declarations on the C# path. File reads, content hashes and commit or rollback rules are unchanged.

The tables `csharp_classes` and `csharp_signatures` share a content hash with the existing constructor summary. The first holds class names, possible receiver types and bases. The [declaration projection](../src/index/managed/signatures.rs) holds type and method names, bases, channel and contract information, parameter names and types, source lines and lookup flags. It excludes calls, effects, controls and method bodies. A path is attached when facts are merged. Missing summaries are populated from existing facts in the same transaction. The first update of an older database can therefore decode all C# facts. Steady-state measurements use indexes already prepared by each version.

### Why cached edges can be retained

Assume a stable source snapshot, valid prior graph, correct summaries and deterministic extraction. An unchanged call can change target or confidence if a definition, its lookup context, a visible candidate or a relevant ancestor changes. The union of both snapshots covers lost and newly visible candidates. WCF implementation links also require the reverse dependency from a contract to its servers. Closing over files and partial classes preserves merged fields and methods. The global construction check covers the remaining cross-project exception. The selector can include extra candidates. The resolver still makes the final binding decision.

A read-only target contributes the same method identity, overload information, inheritance and contract flags as its full class. Its own calls do not participate in the caller's lookup. The store matches its declaration to an existing ID and restricts removal to the write set. Under these conditions the rebuilt links match a clean resolution and the retained links remain valid. New sources of type information would require revisiting this argument.

### Remaining costs

Let `F` be file count, `N` the number of stored nodes, `D` the number of class declarations across selected contexts, `U` the number of type references inspected, `K` the total number of same-name candidates tested and `A` the recorded dependency and partial-declaration links. For bounded identifier length and expected constant-time hash operations the class pass takes `O(F + D + U + K + A)` work, plus visibility checks and string costs. The constant number of work-list traversals takes `O(F + A)`. Auxiliary storage covers summaries and `O(F + D + A)` entries. Repeated definitions in many projects can make `K` as large as `UD`.

Add the [project and file checks](csharp-refresh.md#equivalence-and-work-bounds), bytes decoded for selected facts and declarations, merging, method binding and database work. The summary scan and up to two node scans remain. This is not a bound proportional to changed file count. A shared class used everywhere can still require most callers to be processed.

## Reproduce

Use Windows, PowerShell 7, Python 3.14 and the locked Rust dependencies. Save a trusted [project-group release build](csharp-refresh.md) as `target/release/dominomap-pre-class-refresh.exe`. Build the current version as `target/release/dominomap.exe`. The two SHA-256 digests in this run were `c6d3ca23e6294bef9d389fed6159e8f1cfec69e5af5a1ee80426dcbf39f82954` and `0091f0934f2d4e01b00691a538446f2c8505f125a25d14ab0912ac128bbe9896`.

```powershell
tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- cargo build --release --locked --offline -j 1 --bin dominomap
if ($LASTEXITCODE) { throw "Build stopped" }
function Invoke-ClassMeasurement {
    tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- python -I tools/measure_classes.py @args
    if ($LASTEXITCODE) { throw "Measurement stopped" }
}
foreach ($size in 100,1000,10000) {
    foreach ($shape in 'single','connected','hub') {
        foreach ($state in 'edit','delete','reference') {
            if ($state -eq 'reference' -and $shape -ne 'connected') { continue }
            Invoke-ClassMeasurement $size --shape $shape --state $state --single
        }
    }
}
foreach ($shape in 'hub','single','connected') {
    foreach ($state in 'edit','delete','reference') {
        if ($state -eq 'reference' -and $shape -ne 'connected') { continue }
        Invoke-ClassMeasurement 10000 --shape $shape --state $state
    }
}
foreach ($shape in 'single','connected','hub') {
    foreach ($start in 0,8) {
        $end = $start + 8
        Invoke-ClassMeasurement 10000 --shape $shape --state initial --start-round $start --end-round $end
    }
}
```

The harness emits one JSON row per CLI observation. Combine the two initial ranges before excluding rounds 0 and 1. For each shape, state and version, average sorted samples seven and eight. Preserve all observations including slower runs. Each command uses one job, a 120-second timeout, 2 GiB committed-memory limit and 50% CPU cap.
