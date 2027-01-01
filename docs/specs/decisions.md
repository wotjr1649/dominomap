# Decisions

These choices guide the initial design. The [overview](overview.md) defines the scope.

## Show tables that no file defines
- **Decided** by the owner on 2027-01-01.
- **Why** Sources often hold procedures without `CREATE TABLE` files, and requiring definition files would leave missing tables unfindable. Views are named separately because their definition exists.
- **Results** Take names only from SQL that names the table directly, infer every link to an undefined table and say that its definition is missing. Show a view as a view whose content is not analyzed.
- **Rule** [Tables without a definition and views](overview.md#tables-without-a-definition-and-views).

## Keep what can be read from a damaged SQL file
- **Decided** by the owner on 2027-01-01.
- **Why** A procedure in a damaged file could disappear from an answer without any sign. Keeping the readable parts means one damaged file does not block every query.
- **Alternatives** Aborting the whole refresh was rejected.
- **Results** Report each part that could not be read with its file and line, and count those parts in every summary. An answer with such a count can be incomplete.
- **Rule** [SQL evidence](overview.md#sql-evidence).

## Check all content on every query with up to eight threads
- **Decided** by the owner on 2027-01-01.
- **Why** Reading and hashing every eligible file dominated unchanged queries. An edit can keep a file's size and timestamps, so only its content shows whether it changed.
- **Alternatives** Skipping files by metadata was rejected. A probe on NTFS found that a memory-mapped write left size, file ID, modified time and change time unchanged 20 seconds later. Directory listings kept old values while a writer's handle was open. Reading the change journal was also rejected. It was off on the volume holding the project and turning it on needs administrator rights. On another volume it recorded a mapped write only after the data was flushed.
- **Results** Keep hashing the full content of every file. Share reading and hashing among at most eight threads, counting the calling thread, and no more than the available cores. Scans use more memory and more cores at once. Compare builds on the 10,000-file workload and one with 50 KiB files. See the [measurements](../scan-refresh.md).
- **Revisit when** a refreshed answer differs from a clean rebuild or a cheaper check is shown to catch every write.
- **Rule** [Project structure](overview.md#project-structure).
- **Replaces** The two-reader limit in [full content checks](#preserve-full-content-checks-and-limit-sql-refresh-work).

## Rebind individual calls in unchanged C# callers
- **Decided** by the owner on 2027-01-01.
- **Why** A widely used declaration can change thousands of calls. Each caller may also use a different, unrelated class. Reading every such class and resolving all sibling calls made widespread updates expensive.
- **Alternatives** A persistent call-site index would add work during initial indexing and take extra space. The existing summaries already cover unresolved calls.
- **Results** Use the existing summaries and saved C# facts. Restrict ordinary callers to affected sites and reuse equivalent overload selections during one refresh. Preserve the evidence for each occurrence.
- **Revisit when** saved facts dominate refresh time, a binding input changes or results diverge from a fresh build.
- **Rule** [Call selection](../fanout-refresh.md#call-selection).

## Separate method body edits from declaration changes
- **Decided** by the owner on 2027-01-01.
- **Why** One edit to a widely used class could invalidate every caller even when its public lookup information stayed stable. A previously unresolved call can become valid after a rename.
- **Results** Cache the called names and possible receiver types per method. Check old and new names together and rebind overload groups when declarations change. Use the class plan for uncertain cases, including inheritance, WCF, partial classes and UI evidence.
- **Revisit when** a binding rule changes, a fresh build differs, or storing and checking call summaries costs more than the work saved.
- **Rule** [Method selection](../method-refresh.md#method-selection).

## Cache declarations for read-only dependencies
- **Decided** by the owner on 2027-01-01.
- **Why** A shared type with thousands of callers made the first class selection pass load nearly every class body. Most of the other destinations only contributed declarations.
- **Results** Store the method names, parameter names and types, source lines and resolution flags needed to bind calls. Keep method bodies out of the summary. Measure initial build time and database size alongside refresh time and working set.
- **Revisit when** overload resolution requires additional information or the cost of storing declarations outweighs the savings.
- **Rule** [Class selection](../class-refresh.md#class-selection).

## Narrow connected project updates to affected classes
- **Decided** by the owner on 2027-01-01.
- **Why** One local edit in a large project or chain of projects could rebuild thousands of unrelated classes. Stored edges alone cannot identify a caller that lacked a matching definition.
- **Results** Keep compact type relationships per content hash. Use the union of old and new declarations and visibility to find affected callers. Keep other dependencies read-only. Reconcile shared files and partial declarations together to preserve node ownership.
- **Revisit when** resolution uses a new source of type information, a refreshed result differs from a rebuild or common dependencies dominate refresh time.
- **Rule** [Class selection](../class-refresh.md#class-selection).
- **Replaces** The scope of work inside the selected group in the project refresh decision.

## Refresh connected projects after C# and project changes
- **Decided** by the owner on 2027-01-01.
- **Why** A small C# edit used to decode all facts and reconcile all nodes. References, shared files and WCF implementation links make the previous and current project boundaries relevant.
- **Results** Follow both directions of the old and new project relationships. Reuse SQL destinations. Keep a constructor call name summary in SQLite so the existing cross-project constructor rule can be checked without decoding every class. A change in that global set or a mixed SQL change uses the full comparison.
- **Revisit when** a refreshed answer differs from a rebuild, constructor resolution changes, or large connected projects dominate the measured cost.
- **Rule** [Project structure](overview.md#project-structure).
- **Replaces** The full comparison for C#-only and project-only edits and deletions in the earlier SQL refresh decision.
- **Replaced in part by** [Class selection](#narrow-connected-project-updates-to-affected-classes) narrows the work inside each selected group.

## Preserve full content checks and limit SQL refresh work
- **Decided** by the owner on 2027-01-01.
- **Why** A same-size edit can preserve the timestamp. Reading files dominated unchanged queries, and rebuilding unrelated links cost time on small SQL changes.
- **Results** Keep content hashes and permit up to two file readers when measurements support them. Apply [partial SQL refresh](../sql-analysis.md#partial-sql-refresh) only when the affected callers can be identified and the surviving declarations are stable. The [project refresh decision](#refresh-connected-projects-after-c-and-project-changes) extends partial updates to C# and project changes.
- **Revisit when** the second reader loses its benefit or refreshed evidence differs from a clean rebuild.
- **Replaced in part by** [Eight-thread content checks](#check-all-content-on-every-query-with-up-to-eight-threads) raises the limit of two file readers.

## Use Tree-sitter by default for SQL
- **Decided** by the owner on 2027-01-01.
- **Why** Tree-sitter matched all 94 synthetic cases by meaning and met the extraction latency targets. The legacy reader matched 66 cases and remains available for comparison.
- **Results** Use Tree-sitter for ordinary queries and offer legacy through `--sql-parser legacy`.
- **Revisit when** a regression affects supported SQL or the legacy comparison no longer serves an active use.
- **Rule** [SQL evidence](overview.md#sql-evidence).
- **Replaces** The default-reader choice in [regression scoring](#keep-the-reader-choice-separate-from-regression-scoring).

## Index SQL destinations during graph construction
- **Decided** by the owner on 2027-01-01.
- **Why** Looking through all nodes for each SQL link made large builds costly. Graph construction already visits each table and procedure declaration.
- **Results** Share a temporary lookup by kind, full name and short name across SQL references and C# adapter commands. Preserve candidate order and confidence. This costs memory during a refresh and keeps the SQLite format and query behavior stable.
- **Revisit when** candidate lists diverge from a declaration scan or building the index dominates refresh time or memory.

## Keep the reader choice separate from regression scoring
- **Decided** by the owner on 2027-01-01.
- **Why** The original corpus is available again. A matching total can hide a newly broken case.
- **Results** Keep the [original and new cases](../sql-benchmark.md) separate, compare all 94, retain previously correct cases from each set and check the two historical scope defects. Report the original spelling and identifier-boundary scores separately. The comparison originally kept `legacy` as the default.
- **Revisit when** a parser, grammar or scoring rule changes.
- **Replaced in part by** [Use Tree-sitter by default for SQL](#use-tree-sitter-by-default-for-sql) supersedes the default-reader choice. The scoring decision still applies.

## Require an explicit binding between languages
- **Decided** by the owner on 2027-01-01.
- **Why** The same name can refer to unrelated objects in another language or project.
- **Results** The [proposed architecture](../multilingual-architecture.md) uses typed extensions in one shared representation. Require compatible binding evidence and a unique destination for confirmation. Keep supported alternatives inferred and leave name-only pairs disconnected.
- **Revisit when** a new bridge loses evidence or a change to a candidate fails to invalidate its callers.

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
