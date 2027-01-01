# C# and project refresh on Windows

This page records the project-group baseline. The [class refresh measurements](class-refresh.md) cover the current implementation, which narrows work inside each selected project group.

On 10,000 synthetic files, changing or deleting 100 C# files in one project reduced median update time by about **44%**. Distributing those changes across 100 projects reduced time by **21–23%**. Editing one reference list or deleting one project file cut time by **49%**. The size of the connected group affects the savings. A single large connected application can still require most of the original work.

## Paired results

The [96 pairs](csharp-refresh-pairs.csv) include two warmups and 14 measured pairs for each of six transitions. The executable that ran first alternated every round. All 84 measured pairs favored the new build. Times are process startup through completed `trace --details`, including file reads, parsing changes, graph updates, SQLite and output. Saving is one minus the ratio of the two medians. Peaks are the maximum Windows process working sets among measured runs, excluding Python. Both versions used Tree-sitter for SQL.

| Transition | Before ms | After ms | Saving | Before MiB | After MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| cs-edit | 347.9 | 195.4 | 43.8% | 79.2 | 15.5 |
| cs-delete | 339.2 | 189.4 | 44.2% | 77.6 | 14.4 |
| cs-edit-spread | 358.2 | 282.0 | 21.3% | 79.0 | 43.6 |
| cs-delete-spread | 340.8 | 261.8 | 23.2% | 78.0 | 42.2 |
| project-edit | 344.3 | 175.0 | 49.2% | 80.9 | 15.1 |
| project-delete | 348.2 | 176.9 | 49.2% | 80.3 | 13.8 |

The [scale sweep](csharp-refresh-scale.csv) also records one initial build and six update comparisons at 100, 1,000 and 10,000 files. Each changed state has a separate fresh build. All 18 states matched fresh databases and all three command outputs. At 100 files the new build was faster in 2 of six observations. One C# deletion took 48.565 ms against 31.770 ms previously. At 1,000 and 10,000 files all six observations per size were faster. These are single observations. No sample was discarded and no latency threshold was applied.

### Workload and checks

Measured on 2027-01-01 using Windows build 26300, Intel Core Ultra 9 285H, Rust 1.100.1 and release builds. The [harness](../tools/measure_csharp.py) generates callers and workers with distinct method names, a shared UI and SQL probe, and a second project offering a same-name method. The 10,000 files comprise 9,757 C# files, 242 project files and one SQL file. This fixture exercises cross-project links and small result sets. It does not represent a single fully connected application, a large generated file, or heavy overloading.

- **C# edits and deletions.** Change the called method in 1% of the total file count or remove that many worker files while retaining their callers. The clustered case uses the East project. The spread case uses one worker in each of as many independent modules. At 100 files each case changes one file.
- **Project edit.** Add the West reference to the application. One confirmed target becomes two inferred targets.
- **Project deletion.** Start with both references and delete East's project file. The East source loses ownership. West becomes the only confirmed target.

Each state starts from its own generated inputs. Each timed run starts from a copy of that version's pre-change index, with copying and source mutation outside the timer. The baseline graphs must agree across binaries. Each run must match a clean reconstruction on complete trace output and normalized paths, hashes, facts, spans, node identities and edge evidence, including reasons, flow and confidence. The new constructor cache must also match a fresh one. The first pair per state additionally checks `impact` and `find`. File generation, copying and validation are outside the timing interval. OS file caches remain enabled.

[Project tests](../tests/projects.rs) cover shared sources, reference removal, nested and last manifest deletion, missing constructor summaries and constructor activation across disconnected projects. Both SQL readers retained their [94-case results](sql-benchmark.md). Tree-sitter matched 93 spellings and all 94 meanings. Original case 20 preserves a dot within a quoted identifier. Legacy retained 66 matches. With supporting synthetic declarations and a C# adapter, the 94 inputs also yielded identical normalized graph snapshots and trace and find outputs before and after this change.

## Baseline bottleneck

A separate instrumented release build of the previous implementation timed four successive single-file changes. This diagnostic used 10,000 invented files, with 100 worker projects, an application project, a UI and SQL probe, and a unique three-method class per worker file. One C# method was retargeted and then its file was deleted. A different worker manifest was restricted to one file and then removed. The timings below are single observations in milliseconds. The file phase includes discovery, opening, hashing and changed-file extraction. The remaining columns exclude that phase, query output and transaction commit.

| Change | File phase | Decode saved facts | Assemble classes | Build graph | Sync nodes and edges |
| --- | ---: | ---: | ---: | ---: | ---: |
| C# edit | 355.0 | 144.1 | 52.6 | 60.3 | 88.5 |
| C# deletion | 399.9 | 191.3 | 58.5 | 72.8 | 92.6 |
| Project edit | 358.2 | 169.4 | 60.2 | 99.8 | 137.9 |
| Project deletion | 316.3 | 126.9 | 50.9 | 72.5 | 135.3 |

After the file phase, roughly 345–467 ms went to processing cached data, building the graph and reconciling it with SQLite. The earlier path decoded every retained fact blob and constructed nodes for every project. A manifest edit also marked every class for link resolution. The diagnostic isolates where time went. The paired experiment uses a separate fixture with real cross-project dependencies between invented classes.

## Which files the baseline rebuilt

Every command still reads and hashes eligible files. An unchanged scan skips graph construction. For an edit or deletion confined to C# and project files, [the refresh code](../src/index/managed.rs) selects whole project groups.

1. Take project references from both snapshots and follow them in both directions. Connect the previous and current owners of each shared C# file. A file with no project uses the implicit project only when the source root has no manifests.
2. Start with the changed manifests, owners of changed or deleted C# files, and files with changed membership. Traverse the union until no project can be added. Reassemble all surviving classes in that group in source path order. Paths that lost their project are still in scope for removing obsolete nodes.
3. Recompute the group's links, including unresolved calls, partially declared classes and WCF implementation links. Bind adapter commands to the existing SQL procedure IDs with the usual name and confidence checks. Keep unrelated C# nodes and outgoing SQL links. Commit the new graph and file mappings together.
4. A new path, a simultaneous SQL change, a reset or a change to the global set of constructor call names uses the full comparison. Changes confined to SQL follow the [SQL rules](sql-analysis.md#partial-sql-refresh).

### Constructor calls and older indexes

A constructor body can contribute evidence when a construction of that name exists anywhere among the included classes. The SQLite table `csharp_constructors` stores a sorted list of these **call names** per C# content hash, including an empty list when appropriate. It stores no source text. Multiple paths can use one record. A foreign key removes a summary when the content itself is removed.

For a partial update, compare the union of names from previously included files with the union for current files. The check accounts for ownership changes even when a file's bytes are unchanged. Merging partial classes retains their methods and construction calls, so the union over included files yields the same set as inspecting merged classes. Older databases can populate missing summaries from their saved facts in the transaction. The first such update can decode every C# file. Each version in the timed comparison below started from its own prepared index, so these timings exclude that one-time cost.

### Equivalence and work bounds

Assume the prior graph equals a clean build, the source snapshot is stable and extraction, path comparison and content identity are consistent. Shared source and partial-class membership are closed under the selected group. Direct calls and inherited lookups follow project references. WCF implementations can be found in the reverse direction. An unchanged project outside the group can neither acquire nor lose a candidate across that boundary. The constructor check protects the global exception. SQL destinations remain fixed. These properties allow the store to replace only the selected files' C# graph while preserving every other outgoing edge. They depend on the current resolver. A new way to cross project boundaries would require updating this argument and the tests.

Let `P` count project keys and `R` count their reference links across both snapshots. Let `K` count file memberships with repetitions, `F` the number of paths, `N` the stored nodes and `L` a bound on path and name length. Joining each file's owners through one owner adds at most `O(K)` links. Once membership is known, the traversal needs expected `O((P+R+K)L)` time and space with ordinary hash distribution. Computing ownership also requires path normalization, ancestor searches and ordered map lookups in the [project model](../src/project.rs).

The update still reads all summaries and may scan the node table twice, once for SQL destinations and once for synchronization. Budget up to `O(NL)` for these scans, plus the bytes of summaries read and unioned across paths. File maps and paths require up to `O(FL log(2+F))` comparison work. Add fact decoding for selected contents, partial class assembly, indexed SQLite accesses and the [resolution costs](sql-analysis.md#cost-model) for the selected graph. One connected group can cover the whole project tree. The improvement depends on the number of reachable projects, the size of each and the fixed cost of checking every file.

## Reproduce

Use Windows, PowerShell 7, Python 3.14, the locked Rust dependencies and a C compiler. Save the trusted release build from the [previous refresh step](refresh-benchmark.md) as `target/release/dominomap-pre-csharp-refresh.exe`. Build the current version as `target/release/dominomap.exe`. The SHA-256 digests of the measured executables were `f6dd53fb049bc9cdef17e0575238b0ac5a7e97d97c58485ffe7941984ccf92f4` and `c6d3ca23e6294bef9d389fed6159e8f1cfec69e5af5a1ee80426dcbf39f82954` respectively.

```powershell
tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- cargo build --release --locked --offline -j 1 --bin dominomap
if ($LASTEXITCODE) { throw "Build stopped" }
foreach ($size in 100, 1000) {
    tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- python -I tools/measure_csharp.py $size --state sweep
    if ($LASTEXITCODE) { throw "Sweep stopped" }
}
$states = 'cs-edit','cs-delete','cs-edit-spread','cs-delete-spread','project-edit','project-delete'
foreach ($state in $states) {
    tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- python -I tools/measure_csharp.py 10000 --state $state --single
    if ($LASTEXITCODE) { throw "Large sweep stopped" }
}
foreach ($state in $states) {
    tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- python -I tools/measure_csharp.py 10000 --state $state
    if ($LASTEXITCODE) { throw "Pair comparison stopped" }
}
```

Each command prints JSON records and a completion count. For each state and version, exclude warmups and average the seventh and eighth sorted times. The measured peak is the largest reported process peak among the 14 trials.
