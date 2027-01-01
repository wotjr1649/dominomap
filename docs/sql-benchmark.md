# SQL reader comparison

On this Windows machine Tree-sitter met both extraction latency targets on the synthetic workloads. Legacy was the default at the time. These measurements were made on 2027-01-01 with an Intel Core Ultra 9 285H, Windows build 26300, Rust 1.100.1, Tree-sitter 0.27.3 and [tree-sitter-mssql v2.10.0](https://github.com/wotjr1649/tree-sitter-mssql/commit/2e67699347a8e60c2d00314c09e3ae32c7089bde). The checker comes from the same Git revision. Its own manifest version is 0.0.0.

## Correctness on 94 cases

The [recovered original](../tests/fixtures/sql-parser/original.tsv) and [new development set](../tests/fixtures/sql-parser/cases.tsv) each contain 47 cases. Both run through both readers. Each row scores once, including rows with similar SQL. The [combined test](../src/sql/evaluation/recovered.rs) checks a frozen digest of each corpus after line-ending normalization. It also verifies the wrapper, row order, byte counts, 68 original expected elements and the original procedure name. These are development cases. They do not measure accuracy on unseen applications.

| Corpus | Legacy, exact | Legacy, semantic | Tree-sitter, exact | Tree-sitter, semantic |
| --- | ---: | ---: | ---: | ---: |
| Recovered original | 35/47 | 35/47 | 46/47 | 47/47 |
| New set | 34/47 | 34/47 | 47/47 | 47/47 |
| Combined | 69/94 | 69/94 | 93/94 | 94/94 |

The legacy reader scored 66/94 when Tree-sitter became the default. It gained original 14 and 42 and new `c02` when it stopped recording common table expression names as tables.

An exact score compares sets of operation, name and certainty after decoding each corpus's notation. Original rows use a two-digit ordinal, group, short ID, expected set and statement body. The ordinal is the key because short IDs repeat. The historical prefixes `R I U D E` mean SELECT, INSERT, UPDATE, DELETE and EXEC. A leading `~` marks inference and a standalone `?` means unresolved. The new set uses full operation names, a leading `?` for inference, `!` for unresolved and `-` for an empty set. Duplicated references within a single observation collapse in both sets. Separate tests check line evidence, ambiguity and cache edits.

The only semantic exception is original 20. The stored expectation `R:dbo.Item.History` remains unchanged. The SQL spells the table `dbo.[Item.History]`, a schema and a single leaf containing a dot. For this case alone the semantic scorer requires the singleton `SELECT:dbo.[Item.History]`. The flattened spelling is an exact historical match but does not demonstrate the leaf boundary. No global punctuation stripping or extra target is accepted.

The original reader's 33 historical successes and the 33 legacy successes in the new set are checked by membership, not by totals. Tree-sitter retained all 66. It also retained all 47 previously correct results of the new reader on the new set. Original 39 reads `sales.Red` and writes `sales.Blue` despite alias reuse. Original 42 reads `sales.A` and `sales.B` without treating CTE `q` as a table. Those two failures belonged to an earlier comparison extractor. Both readers now pass them.

### Mismatches and causes

Every legacy mismatch is listed below. The only Tree-sitter exact mismatch is original 20. There are no other semantic mismatches.

| Legacy limitation | Original ordinals | New IDs | Observed effect |
| --- | --- | --- | --- |
| TOP on direct DML | 11, 12, 13 | c03, c04, c05 | The write target is missing. INSERT can retain the source read. |
| Write through a CTE | 15 | c08 | The write target is unresolved. |
| MERGE actions | 16 | c06, c10 | Each action is reported as an unresolved write. The target and the USING source are missed. |
| OUTPUT INTO | 17 | c07, x02, x03 | The additional destination insert is absent. |
| Quoted dot in a name | 20 | b08 | No table reference is returned. |
| Reconstructed TOP | 25, 43, 44 | s04 | Only an unresolved reference remains. |
| Reconstructed MERGE | 46 | s05 | The action is an unresolved write. Its target and the read are lost. |
| Nested execution | 47 | s03 | The inner delete is unresolved. |

The regenerated batch tests retain inferred confidence for names recovered from literals or variable assignments. Original 29, 30, 32 and 45 distinguish fixed and input-dependent targets. Original 34 checks that an output parameter can invalidate an earlier value. The [additional regression tests](../src/sql/evaluation.rs) also isolate errors in neighboring statements and evaluate an ambiguous CTE write.

### Reconstructing the original inputs

Concatenate the following escaped prefix, each original body, and the escaped suffix using LF. Do not add a BOM or a final newline. Row 36 decodes the transport escape for `>`. The first 35 procedures total 5,394 UTF-8 bytes and all 47 total 7,272 bytes.

```text
prefix = "CREATE PROCEDURE dbo.Probe @flag int, @input nvarchar(128) AS\nBEGIN\nDECLARE @rc int;\n"
suffix = "\nEND;"
```

The large original input consists of `CREATE PROC dbo.Bulk AS BEGIN`, LF, 1,500 repetitions of the same JOIN statement with LF, and `END;`. The [timing code](../src/sql/evaluation.rs) checks the exact 109,534-byte length and the original line numbers of all 3,000 reads.

The checker caught an undelimited reserved word in the initial examples. The final fixtures delimit `[Save]` and preserve brackets around a dot inside an identifier. The development process used these inputs to refine the implementation. On four separate invalid statements the tree alone flagged two, and `tree_check::inspect` flagged all four. Ordinary queries use `dynamic_sql` and structural error checks. The additional constraint checks run in tests and the diagnostic example. A query can therefore miss a constraint-only issue.

## Latency and memory

| Release measurement | Legacy | Tree-sitter | Tree-sitter target |
| --- | ---: | ---: | ---: |
| Original 35 procedures, 5,394 bytes | 0.121 ms | 1.397 ms | ≤ 3 ms |
| Original 1,500 joins, 109,534 bytes | 4.072 ms | 48.272 ms | ≤ 100 ms |
| New 35 procedures, 5,394 bytes | 0.124 ms | 1.391 ms | ≤ 3 ms |
| New 1,500 joins, 109,534 bytes | 4.192 ms | 48.560 ms | ≤ 100 ms |
| Peak working set sampled across both workloads per reader | 10.36 MiB | 15.80 MiB | — |
| Warehouse CLI, new database, one observation | 62.194 ms | 48.650 ms | — |
| Warehouse CLI, existing database, median | 16.730 ms | 17.741 ms | — |

The original workloads passed both thresholds. Tree-sitter used about 11.5× and 11.9× the legacy extraction time on the recovered inputs. An earlier prototype measured 0.1783/1.4715 ms for 35 and 4.9832/54.4447 ms for the large input (legacy/experimental). Different builds, sampling conditions and implementations preclude attributing the changes to a single optimization. The separate new-set run before recovery measured 0.128/1.498 ms and 4.277/52.118 ms. Its sampled process peaks were 9.86/15.33 MiB. The harness now runs both input sets per process.

Each median uses two warmups and 14 measured repetitions, averaging the seventh and eighth sorted samples. The extraction timer includes syntax, source ranges, resolution, variable flow and nested parsing. It excludes input generation, disk and SQLite. Only the new 35-case timing workload adds a block, a local declaration, `SET NOCOUNT ON` and 154 whitespace bytes across the inputs. The original uses its exact historical envelope.

The [Windows harness](../tools/measure-sql.ps1) runs separate release test processes, polling their OS peak working sets at approximately 5 ms intervals (7 successful polls for legacy and 109 for Tree-sitter). It can miss activity after the final poll. The smaller [warehouse CLI probe](../tests/fixtures/dynamic) checks the inferred `dbo.StockLive` link on every launch. It includes startup, scanning, SQLite and redirected output. A single cold observation depends on filesystem cache and startup state. See the [scale experiment](scale-benchmark.md) for larger complete queries.

## Reproduce on Windows

Run from the repository root with PowerShell 7, a Rust toolchain, a C compiler and Git access to the pinned repository. The commands below use the local resource limiter. Each build or experiment runs alone.

```powershell
tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- cargo test --locked -j 1 -- --test-threads=1 --nocapture
tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- cargo build --release --locked -j 1 --bin dominomap
$artifacts = tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- cargo test --release --locked -j 1 --bin dominomap --no-run --message-format=json
$test = $artifacts | Where-Object { $_.StartsWith('{') } | ConvertFrom-Json | Where-Object { $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'dominomap' -and $_.profile.test -and $_.executable } | Select-Object -Last 1
tether --timeout 120 --mem-mb 2048 --cpu-pct 50 -- pwsh -NoProfile -File tools/measure-sql.ps1 -TestExe $test.executable
```

To investigate one invented statement, pipe its text to `cargo run --locked --example inspect_sql`. The diagnostic reads standard input, prints the syntax tree and the checker report, and returns a nonzero status for invalid input. Neither reader runs T-SQL or contacts a database server.

The [cost model](sql-analysis.md) describes the assumptions behind the bounds. Results here are machine-specific. The measurement excludes a live SQL Server 2008 check and the separate application evaluation.
