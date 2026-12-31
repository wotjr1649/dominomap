# Decisions

These choices guide the initial design. The [overview](overview.md) defines the scope.

## Expand only after measuring usefulness
- **Decided** by the owner on 2026-12-31.
- **Why** A small comparison can reveal whether the graph helps beyond text search.
- **Results** Use the same model and sources with and without the tool. Count each wrong or incomplete answer once. Require two fewer errors across ten questions. Defer judgment if the baseline gets nine or ten right.
- **Revisit when** the baseline leaves too little room for improvement or reviewers dispute an answer key.

## Return a summary before the evidence
- **Decided** by the owner on 2026-12-31.
- **Why** Long lists can obscure the affected areas.
- **Results** Expand to tab-separated rows with a single header and file and line references.
- **Revisit when** an assistant misreads columns or loses a source location.

## Share one graph across languages
- **Decided** by the owner on 2026-12-31.
- **Why** Impact analysis and forward tracing follow the same links in opposite directions.
- **Results** Start with one Rust crate. Extract facts per language, resolve links together and update affected records in local SQLite at query time.
- **Revisit when** a new language cannot share the link rules or updates miss changed files.
