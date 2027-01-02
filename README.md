# dominomap

**A local Rust tool in development to help coding assistants find code by name or screen text, trace a button click to SQL and identify screens a database change could affect.**

The prototype follows the [order](tests/fixtures/order), [inventory](tests/fixtures/changes) and [shipping](tests/fixtures/dialog) examples in both directions. Try it from the repository root with Rust, Cargo and a C compiler. The first build needs access to the [pinned SQL grammar and checker](https://github.com/wotjr1649/tree-sitter-mssql/commit/2e67699347a8e60c2d00314c09e3ae32c7089bde) unless both are cached.

## Why

A search for a column name can miss the button that triggers a stored procedure. dominomap aims to show the calls in between and identify gaps in the evidence.

## Results

The goal is two fewer wrong or incomplete answers across ten questions compared with text search alone. The improvement has not been measured yet.

## First use

```sh
cargo run --locked -- find "주문저장" --root tests/fixtures/order --db orders.sqlite3 --details
cargo run --locked -- trace "주문 저장" --root tests/fixtures/order --db orders.sqlite3 --details
cargo run --locked -- impact Orders --root tests/fixtures/order --db orders.sqlite3 --details
```

The first query finds **주문 저장** (Save order) even without a space in the search term. The second follows eight links from that button to `dbo.Orders`. The third follows the same evidence in reverse. Omit `--details` for a plain-text report.

Search also finds partial matches in declarations, screen labels, comments and procedure headers. Exact names and labels come first. If several buttons or tables share a name, use the file and line from `find --details` to select the starting point with `--at OrderForm.Designer.cs:13`.

The source root defaults to the current directory. The database defaults to `./dominomap.sqlite3` even when you specify `--root`. Use a separate `--db` for each source root.

Use an optional [exclusion list or deployment list](docs/specs/overview.md#local-lists) to describe a local project. The examples need neither file.

### Compare reads and writes

```sh
cargo run --locked -- trace "재고 조회" --root tests/fixtures/changes --db inventory.sqlite3 --details
cargo run --locked -- trace "재고 저장" --root tests/fixtures/changes --db inventory.sqlite3 --details
cargo run --locked -- trace "재고 수정" --root tests/fixtures/changes --db inventory.sqlite3 --details
cargo run --locked -- impact Locations --root tests/fixtures/changes --db inventory.sqlite3 --details
```

The query button reads stock and locations. Save lists three possible writes because the row state is unknown. Edit passes modified rows, so only the update remains. Tracing `Locations` back leads to the query button.

### Follow a dialog

```sh
cargo run --locked -- trace "배송 편집" --root tests/fixtures/dialog --db dialog.sqlite3 --details
cargo run --locked -- impact Shipments --root tests/fixtures/dialog --db dialog.sqlite3 --details
cargo run --locked -- trace "저장 후 전송" --root tests/fixtures/dialog --db dialog.sqlite3 --details
cargo run --locked -- trace "도착 알림" --root tests/fixtures/dialog --db dialog.sqlite3 --details
```

Edit passes a shipment ID and memo into the dialog. The caller refreshes the display on `DialogResult.OK`. The reverse query finds two buttons inside the dialog that can save a shipment.

In the third query, look for the early return that skips sending when `Persist` fails. The last query follows an inherited method to the arrival board. The source shows the notification call but cannot establish delivery.

### Trace dynamic SQL

```sh
cargo run --locked -- trace "창고 재고 확인" --root tests/fixtures/dynamic --db dynamic.sqlite3 --details
cargo run --locked -- impact StockLive --root tests/fixtures/dynamic --db dynamic.sqlite3 --details
```

In the [warehouse procedure](tests/fixtures/dynamic/Warehouse.sql), the direct read of `dbo.StockCatalog` is confirmed. The reconstructed read of `dbo.StockLive` is inferred. The joined table depends on a caller's input, so its name remains unresolved. The reverse query leads from `StockLive` back to the button.

### Compare SQL readers

All three commands use Tree-sitter by default. Select the legacy reader explicitly to compare results.

```sh
cargo run --locked -- trace "창고 재고 확인" --root tests/fixtures/dynamic --db dynamic.sqlite3 --sql-parser legacy --details
```

Switching readers in the same database refreshes SQL facts and affected links. C# and project facts stay cached. Tree-sitter resolves statement-local aliases, common table expressions, `TOP`, `MERGE` actions and `OUTPUT INTO`. It reports damaged statements as unresolved where the parser can isolate them and counts each damaged line as an unread SQL part. The legacy reader has no syntax check. The [94-case comparison](docs/sql-benchmark.md) distinguishes exact and semantic scores and lists the mismatches.

## How it works

The CLI follows event handlers, typed calls, WCF operations and adapter commands through procedures to SQL reads and writes. It uses project references, receiver types and arguments to narrow down same-name calls, and lists a call on an unknown receiver as unresolved when a scanned method has that name. It finds a receiver's type through namespaces, `using` directives, properties, inherited members, casts and static type names, and follows scanned base classes to an inherited method. Where several candidates remain or a call sits inside a lambda or local function, the report marks the link as inferred.

The reason column shows arguments, conditions and locations. Numbers such as `#002` identify occurrences within a method. They describe code order, which can differ from runtime order. Expressions retain identifiers and simple column keys while masking ordinary string and numeric values.

A table that procedures name but no SQL file creates is still listed, marked `table definition not found`, and `impact` can start from it. A view is listed by name, but what it reads is not analyzed. The [rules](docs/specs/overview.md#tables-without-a-definition-and-views) say which names count as tables.

Each query reads and hashes the full content of the source files on up to eight threads. SQLite caches parsed facts by content and keeps links for each project. Changed or deleted files trigger updates to affected links. Deletions persist even if the requested button or table disappears. A failed read or a different source root leaves the saved index intact.

## Limits

- This prototype reads UTF-8 C# and T-SQL locally. It does not run the target or verify runtime data, deployment or database changes.
- Project matching supports simple SDK projects and literal `Compile` and `ProjectReference` paths. It does not evaluate MSBuild. Type names are looked up among scanned sources, without nested types, `using static` or `global using`. Calls are not followed to an override that may run instead or through interface dispatch. The [rules for inherited methods](docs/specs/overview.md#inherited-methods-and-casts) list other limits. Row state tracking covers the first argument and the filter patterns in the examples.
- View content and triggers are not analyzed. `impact` on a table does not reach callers that use it only through them.
- A partial path reports the unresolved step and exits successfully. So does a query over damaged SQL, whose unread parts the summary counts. Missing or ambiguous starting points, file errors and database errors return a failure status.
- Dynamic SQL analysis covers literal text, concatenation, local variable assignments, `IF/ELSE` branches and `WHILE` loops. It does not evaluate loop conditions, arbitrary functions or remote execution.

Run the synthetic checks with `cargo test --locked -- --test-threads=1`. The [Windows workflow](.github/workflows/ci.yml) runs formatting, Clippy and tests on pull requests.

## Documentation

- [Using dominomap with Codex and Claude Code](docs/assistant-guide.md)
- [Scope and evidence rules](docs/specs/overview.md)
- [Reader boundaries, invariants and cost model](docs/sql-analysis.md)
- [SQL name index performance and rebuild checks](docs/sql-index-benchmark.md)
- [Unchanged queries, SQL edits and deletions](docs/refresh-benchmark.md)
- [Reading and hashing sources on up to eight threads](docs/scan-refresh.md)
- [Method refresh and shared C# services](docs/method-refresh.md)
- [Refreshing thousands of calls to a changed method](docs/fanout-refresh.md)
- [Class refresh in large C# projects](docs/class-refresh.md)
- [Earlier project-group refresh measurements](docs/csharp-refresh.md)
- [Proposed architecture for multiple languages](docs/multilingual-architecture.md)
- [Tree-sitter grammar candidates for later languages](docs/grammar-candidates.md)
- [Design decisions](docs/specs/decisions.md)

## License

[MIT](https://opensource.org/license/mit)
