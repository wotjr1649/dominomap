# Reading and hashing sources on up to eight threads

On 10,000 invented files, queries on unchanged sources took **29–76% less time** at the median, and the new build was faster in 126 of 126 measured pairs. Refreshing after an edit or deletion of 1% of the files took 22–73% less. Initial analysis changed little. At 1,000 files unchanged queries took 14–61% less. At 100 files no unchanged median was more than 0.5 ms slower. Every query still reads and hashes the full content of every eligible file.

## Results at 10,000 files

Each row compares 14 alternating pairs after two warmups. Times are medians of the whole CLI process in milliseconds. Memory is the highest CLI working set for each build. SQLite size was the same for both builds in every pair. See the [full paired observations](scan-refresh-pairs.csv).

| Input | Operation | Before ms | After ms | Time saved | Faster pairs | Peak MiB before → after | SQLite MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 512 B SQL | Unchanged `trace` | 117.5 | 70.3 | 40.2% | 14/14 | 8.5 → 9.4 | 13.33 |
| 512 B SQL | Unchanged `impact` | 117.2 | 72.3 | 38.4% | 14/14 | 8.5 → 9.4 | 13.33 |
| 512 B SQL | Unchanged `find` | 146.9 | 102.8 | 30.0% | 14/14 | 10.2 → 11.2 | 13.33 |
| 512 B SQL | Edit 1% of files | 162.2 | 114.0 | 29.7% | 14/14 | 10.4 → 11.3 | 13.44 |
| 512 B SQL | Delete 1% of files | 167.8 | 110.5 | 34.2% | 14/14 | 9.2 → 9.4 | 13.33 |
| 512 B SQL | Initial analysis | 1,179.0 | 1,123.4 | 4.7% | 11/14 | 64.2 → 64.2 | 13.33 |
| 50 KiB SQL | Unchanged `trace` | 354.4 | 95.1 | 73.2% | 14/14 | 8.5 → 9.4 | 13.35 |
| 50 KiB SQL | Unchanged `impact` | 398.5 | 94.6 | 76.2% | 14/14 | 8.4 → 9.4 | 13.35 |
| 50 KiB SQL | Unchanged `find` | 446.5 | 163.0 | 63.5% | 14/14 | 10.1 → 17.0 | 13.35 |
| 50 KiB SQL | Edit 1% of files | 562.4 | 220.3 | 60.8% | 14/14 | 10.4 → 14.1 | 13.45 |
| 50 KiB SQL | Delete 1% of files | 545.7 | 149.0 | 72.7% | 14/14 | 9.2 → 9.4 | 13.35 |
| 50 KiB SQL | Initial analysis | 9,103.8 | 8,760.2 | 3.8% | 12/14 | 64.2 → 64.3 | 13.35 |
| C# projects | Unchanged `trace` | 159.8 | 85.8 | 46.3% | 14/14 | 8.6 → 9.7 | 27.14 |
| C# projects | Unchanged `impact` | 150.4 | 80.9 | 46.2% | 14/14 | 8.6 → 9.7 | 27.14 |
| C# projects | Unchanged `find` | 159.9 | 113.6 | 28.9% | 14/14 | 10.4 → 11.4 | 27.14 |
| C# projects | Edit 1% of files | 319.6 | 249.3 | 22.0% | 13/14 | 26.1 → 25.8 | 27.36 |
| C# projects | Delete 1% of files | 246.9 | 192.0 | 22.2% | 14/14 | 25.5 → 25.3 | 27.16 |
| C# projects | Initial analysis | 1,496.2 | 1,458.3 | 2.5% | 9/14 | 93.8 → 93.9 | 27.14 |

The three inputs are:

- **512 B SQL.** A C# adapter, an anchor SQL file and generated 512-byte SQL files with four procedures each. This is the `nodes` shape of the [scale benchmark](scale-benchmark.md#experiment-design).
- **50 KiB SQL.** The same SQL, padded with spaces to 50 KiB per file.
- **C# projects.** The shared-service projects of the [fan-out benchmark](fanout-refresh.md).

An edit or deletion touches 1% of the files, and each starts from the initial index. On the SQL inputs an edit changes which tables are read and keeps each file's size. On the C# projects both touch worker classes.

- **Unchanged sources.** The new build was faster in 126 of 126 pairs. `find` gained less than `trace` and `impact` on every input. It needs the text of every file and matches it on the calling thread.
- **Edits and deletions.** The new build was faster in 83 of 84 pairs.
- **Initial analysis.** The median fell 2.5–4.7% and the new build was faster in 32 of 42 pairs. The timing ranges of the two builds overlap on every input. Treat this as little or no gain.
- **Memory.** Peak working set rose by at most 6.9 MiB, on unchanged `find` over the 50 KiB files. It was slightly lower for the C# edit and deletion.
- **Storage.** The database size, stored keys and format did not change.

## Smaller projects

Unchanged queries at 100 and 1,000 files were measured like those at 10,000, with 14 pairs after two warmups. Times are medians in milliseconds. See the [paired observations](scan-refresh-small.csv).

| Input | Operation | 100 files, before → after ms | Faster pairs | 1,000 files, before → after ms | Faster pairs |
| --- | --- | ---: | ---: | ---: | ---: |
| 512 B SQL | Unchanged `trace` | 19.7 → 19.7 | 6/14 | 32.7 → 28.0 | 13/14 |
| 512 B SQL | Unchanged `impact` | 19.6 → 20.0 | 5/14 | 35.6 → 28.7 | 14/14 |
| 512 B SQL | Unchanged `find` | 19.3 → 19.8 | 5/14 | 36.4 → 29.9 | 14/14 |
| 50 KiB SQL | Unchanged `trace` | 24.5 → 21.8 | 11/14 | 72.0 → 28.0 | 14/14 |
| 50 KiB SQL | Unchanged `impact` | 23.4 → 19.7 | 14/14 | 61.6 → 27.1 | 14/14 |
| 50 KiB SQL | Unchanged `find` | 23.8 → 21.4 | 12/14 | 56.2 → 34.5 | 14/14 |
| C# projects | Unchanged `trace` | 23.5 → 22.9 | 7/14 | 31.0 → 24.9 | 14/14 |
| C# projects | Unchanged `impact` | 20.4 → 19.6 | 10/14 | 30.3 → 24.6 | 13/14 |
| C# projects | Unchanged `find` | 21.4 → 21.3 | 10/14 | 38.1 → 28.1 | 14/14 |

- **100 files.** No median was more than 0.5 ms slower, and the new build was faster in 80 of 126 pairs. On the 50 KiB files it saved 2.4–3.6 ms. On the other two inputs the medians differ by less than 1 ms, which is no clear gain or loss.
- **1,000 files.** Queries took 14–61% less and the new build was faster in 124 of 126 pairs.
- **Memory.** Peak working set rose by at most 6.6 MiB.

Edits, deletions and initial analysis at these sizes were measured once each. Each cell below is a single pair, before → after in milliseconds. See the [single observations](scan-refresh-scale.csv). That file also holds one unchanged pair per case, which the paired runs above replace.

| Operation | 100 · 512 B SQL | 100 · 50 KiB SQL | 100 · C# projects | 1,000 · 512 B SQL | 1,000 · 50 KiB SQL | 1,000 · C# projects |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Edit 1% of files | 25.4 → 26.7 | 32.9 → 28.8 | 25.6 → 31.0 | 39.2 → 36.2 | 70.2 → 44.8 | 49.7 → 40.8 |
| Delete 1% of files | 28.6 → 26.0 | 42.8 → 27.3 | 27.6 → 27.5 | 39.9 → 36.7 | 67.2 → 37.6 | 49.8 → 57.9 |
| Initial analysis | 39.6 → 39.9 | 112.9 → 1,766.5 | 42.5 → 759.1 | 719.5 → 112.4 | 836.9 → 780.0 | 158.0 → 147.8 |

Three initial analyses took 0.7–1.8 s, 6 to 18 times as long as the other build in the same pair. Two of them were the new build and one the earlier build. A single pair cannot separate a build effect from a delay on the machine, so these three pairs support no comparison. Apart from them, no edit, deletion or initial analysis at 100 files was more than 5.4 ms slower. At 1,000 files the C# deletion was the only slower pair.

## Where the time went

The change spreads reading and hashing over several threads. Parsing, graph construction and SQLite writes still run on one thread.

| Median ms saved | 512 B SQL | 50 KiB SQL | C# projects |
| --- | ---: | ---: | ---: |
| Unchanged `trace` | 47.2 | 259.3 | 74.0 |
| Edit 1% of files | 48.2 | 342.1 | 70.3 |
| Delete 1% of files | 57.3 | 396.7 | 54.8 |
| Initial analysis | 55.6 | 343.7 | 37.9 |

On each input the milliseconds saved are of the same order for an unchanged query, a small change and an initial analysis. The totals are not. Parsing and writing dominate an initial analysis, so its relative gain is small. The graph update after a C# edit or deletion also stays on one thread, which lowers the relative gain there.

File size shows the same effect. Before the change, unchanged `trace` took 237.0 ms longer on the 50 KiB files than on the 512 B files. After it, the difference was 24.9 ms. These are whole-process times. The measured builds were not instrumented by phase.

## How the scan works

[The reader](../src/index/read.rs) uses up to eight threads, counting the calling thread, and no more than the available cores. With fewer than four files it uses the calling thread alone.

1. Paths are sorted. Each thread takes every `n`th path, where `n` is the number of threads. The calling thread receives results in path order, so failures, database rows and output keep their order.
2. Each thread reuses one read buffer. It computes the stored key from the same reader prefix, extension and content as before, so existing databases stay valid.
3. A helper keeps at most 128 KiB of one file. If the key matches the indexed one, it passes on the key alone.
4. A helper hashes a larger indexed file in pieces. If the key differs, the calling thread reads the file again and computes the key from the bytes it parses.
5. For `find` or a new path, a helper hands a larger file over while it is still open. The calling thread finishes the read, so the file is read and hashed once.
6. Each helper queues up to 16 results. If a thread cannot start, the calling thread takes its paths. If the query stops early, the helpers stop.

## Cost and limits

- **Memory.** Helpers and their queues hold at most about 15 MiB of file content: seven helpers, 17 results each and 128 KiB per result. Each thread also has a 128 KiB read buffer. Many large files can use the whole allowance, which these inputs do not.
- **Processors.** A scan now keeps several cores busy at once. Total processor time was not measured.
- **Large files.** `find` and initial analysis read files above 128 KiB on the calling thread, one at a time, so those files gain nothing there. A changed file above that size is read twice. None of the measured inputs contains such files.
- **Saving by rename.** While a query reads a file, an editor that saves by renaming a new file over it can get an access error. The earlier build had the same window. Reading several files at once and holding large files open in a queue make it somewhat more frequent.
- **Small projects.** At 100 files unchanged queries saved 2.4–3.6 ms on the 50 KiB files and were about even on the other two inputs.
- **Not measured.** Machines with fewer than eight cores, a cold file cache, network drives, file systems other than NTFS and projects with many large files.

## Equivalence checks

The harness checks every pair:

- The output matches the earlier build byte for byte.
- The normalized database matches a fresh analysis by the earlier build, including file keys, facts, search spans, nodes and edges. Integrity and foreign key checks pass. Unchanged queries leave it as it was.
- Both builds produce databases of the same size.
- Each row records both SHA-256 digests. A run fails if either executable changes before it ends.

After an edit or deletion, `impact` and `find` are also compared on the first pair of each run.

A separate review ran further checks on the same executable. Its scripts are not part of this repository.

- With each SQL reader, both builds gave the same result case by case on the [94 SQL cases](sql-benchmark.md). Tree-sitter scored 94/94 by identifier meaning and 93/94 by historical spelling. The legacy reader scored 66/94. A combined index of the cases gave identical `trace` and `find` output and normalized databases.
- Missed-change scenarios passed 467 steps per reader, 435 of them with a change. They include same-size edits with restored timestamps, memory-mapped writes, writes through a hard link or an open handle, renames, deletions, byte order mark changes, invalid UTF-8, locked files, sizes around 128 KiB and writes during queries.
- A database written by either build was read by the other without change. Exit codes, output and error order matched in the failure cases.

[Tests in the reader](../src/index/read.rs) cover order, per-file errors, early stop and sizes around the limit. An [integration test](../tests/incremental.rs) covers a same-size edit with a preserved timestamp in a file too large for a helper to keep.

## How to reproduce

Run on Windows with Python 3.14, Rust 1.100.1, a C compiler and the locked dependencies available offline. These measurements used an Intel Core Ultra 9 285H with 16 logical processors, Windows build 26300 and release builds on 2027-01-01. No other build, test or benchmark ran at the same time. Ordinary desktop processes stayed open, with a background processor load of 10–30% before the runs.

The [harness](../tools/measure_scan.py) generates invented sources in a temporary directory inside `target`. It expects the earlier executable at `target/release/dominomap-pre-parallel.exe` and refuses any other digest. That is the build measured as "after" in the [fan-out benchmark](fanout-refresh.md#how-to-reproduce).

| Build | SHA-256 |
| --- | --- |
| Before | `b002f12f3dcb266e7cdfe2c4461068c880b34d9c496efccef7529da738db2223` |
| After | `2dad537f6981f1edbfe01dd1d36fe549749a97f791cd297a15a367ba4321133b` |

```powershell
tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- cargo build --release --locked --offline -j 1 --bin dominomap
if ($LASTEXITCODE) { throw "Build stopped" }
function Invoke-ScanMeasurement {
    tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- python -I tools/measure_scan.py @args
    if ($LASTEXITCODE) { throw "Measurement stopped" }
}
function Invoke-Rounds($Shape, $State, $Size, [string[]]$Extra = @()) {
    for ($start = 0; $start -lt 16; $start += $Size) {
        Invoke-ScanMeasurement 10000 --shape $Shape --state $State @Extra --start-round $start --end-round ($start + $Size)
    }
}

$shapes = 'nodes', 'nodes-50k', 'csharp'
foreach ($count in 100, 1000) {
    foreach ($shape in $shapes) {
        foreach ($state in 'warm', 'edit-1', 'delete-1', 'initial') {
            Invoke-ScanMeasurement $count --shape $shape --state $state --single
        }
    }
}
foreach ($count in 100, 1000) {
    foreach ($shape in $shapes) {
        Invoke-ScanMeasurement $count --shape $shape --state warm
    }
}
foreach ($shape in $shapes) {
    foreach ($command in 'trace', 'impact', 'find') {
        Invoke-Rounds $shape warm 16 @('--command', $command)
    }
}
foreach ($shape in $shapes) {
    $size = if ($shape -eq 'nodes') { 16 } else { 8 }
    Invoke-Rounds $shape edit-1 $size
    Invoke-Rounds $shape delete-1 $size
}
foreach ($shape in $shapes) {
    $size = if ($shape -eq 'nodes-50k') { 4 } else { 8 }
    Invoke-Rounds $shape initial $size
}
```

Commands ran one at a time, each under a 120-second, 2 GiB and 50% CPU limit. The range arguments select global round indices with an exclusive end. Rounds 0 and 1 are warmups, and even rounds run the earlier build first. Unchanged queries from both builds use one index saved by the earlier build. Each timed edit or deletion starts from a copy of that build's initial index. Each initial analysis uses a new database, after the harness has read every generated file once. Fixture generation, copying and comparison run outside the timed interval.
