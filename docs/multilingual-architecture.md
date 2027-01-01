# Multilingual architecture

This proposal keeps source analysis in one Rust crate and defines how additional languages would share facts, resolution and storage. Today the crate reads C#, C# project manifests and T-SQL, with two selectable SQL readers. The other languages are candidates. The [scope](specs/overview.md) describes shipped behavior and the [grammar survey](grammar-candidates.md) records candidate versions and known limits.

## Analysis boundaries

1. **Project discovery** reads supported manifests and assigns a file to zero or more contexts. A context records a source root, project or package, and an explicitly selected or statically known configuration such as target or database. Shared files keep separate bindings in each owning context. Import and reference declarations define candidate visibility. Missing or conflicting metadata makes visibility incomplete. The scanner never executes manifests, package hooks, build scripts, migrations or application code, and it never downloads dependencies.
2. **Syntax extraction** parses a source buffer and returns source occurrences, names, declarations, imports, search spans and diagnostics. A successful parse establishes the syntax of an occurrence. Its meaning depends on the language rules and project context. Read untrusted source as data.
3. **Language resolution** derives candidate keys and applies the supported lexical scope, imports, receiver types, signatures and native delegation rules. Typed extensions retain details such as a C# adapter binding, SQL statement scope, TypeScript type-only import or Rust export ABI. Optional data-flow analysis can refine a represented value. A value outside that analysis becomes unknown.
4. **Shared resolution and storage** enforce evidence and completeness rules, resolve explicit bridges, record dependencies and publish a local graph transactionally. Trace and impact traverse those same accepted edges in opposite directions. Search spans use the same locations and do not establish a call, import or write.

## Proposed interfaces

These are internal interfaces for typed modules within the crate. They are not the current API. Use one common fact schema for declarations and occurrences, and a tagged payload for language details that a resolver actually consumes.

```rust
struct SourceSpan { start_byte: u64, end_byte: u64 }
struct Site { file: FileId, revision: ContentKey, span: SourceSpan }
struct FactPacket {
    schema_version: u32,
    reader: ReaderKey,
    facts: Vec<Fact>,
    search_spans: Vec<SearchSpan>,
    diagnostics: Vec<Diagnostic>,
}
enum Fact {
    Declare { entity: LocalEntity, site: SourceSpan, extra: LanguageFact },
    Reference {
        owner: LocalEntity,
        occurrence: SourceSpan,
        operation: Operation,
        target: SymbolQuery,
        extra: LanguageFact,
    },
}
enum LanguageFact {
    None,
    CSharp(CSharpFact),
    TSql(TSqlFact),
    // A new typed variant requires a reader and tests for its semantics.
}
trait LanguageReader {
    fn key(&self) -> ReaderKey;
    fn read(&self, source: &SourceBuffer) -> Result<FactPacket, ReadError>;
}
trait ProjectResolver {
    fn discover(&self, files: &Inventory) -> Result<ProjectMap, ReadError>;
    fn contexts(&self, file: FileId, map: &ProjectMap) -> Vec<ProjectContext>;
}
trait SemanticResolver {
    fn dependencies(&self, fact: &Fact, context: &ProjectContext) -> LookupPlan;
    fn evaluate(&self, fact: &Fact, available: &CandidateView) -> Resolution;
}
trait BridgeRule {
    fn domain(&self) -> BridgeDomain;
    fn binding(&self, source: &Occurrence) -> Option<Binding>;
    fn resolve(&self, binding: &Binding, available: &CandidateView) -> Resolution;
}
struct Resolution {
    candidates: Vec<Candidate>,
    evidence: Vec<Site>,
    dependencies: Vec<DependencyKey>,
    coverage: Coverage,
    reason: Reason,
}
```

The shared operation identifies the action, such as call, import, read, insert, update or delete. A symbol query keeps the namespace, original spelling, optional receiver and signature constraints. The resolver receives an immutable view of an already collected inventory. The engine assigns the final grade from the evidence and records the keys the resolver consulted. A reader cannot directly mutate SQLite, assign a runtime outcome or bypass the bridge rule.

The migration can start by adapting existing C# declarations and SQL accesses to fact packets. Run the current and proposed resolvers on the same synthetic fixtures and compare occurrence identities, operations, evidence and explicit gaps. Move the C# adapter binding into a bridge rule only after those results agree. Keep the existing SQL reader choice independent of this migration.

`SourceBuffer` includes the language and dialect needed for extraction. A packet uses file-relative coordinates and excludes absolute paths so identical content can share extraction. File and revision identity bind it to source after reading. A lookup plan gives the resolver scoped keys and configuration inputs. A candidate view records the searched scope and whether each bucket was complete, including an empty bucket. Resolution records a confirmed edge, inferred candidate edges with justification, or an unresolved occurrence with its reason. Actual lookup keys consulted during evaluation are also retained when lookups depend on earlier results.

## Identities and evidence

- A file ID uses a root-relative path under a scanner root ID. Case handling follows the selected filesystem and language namespace rules. Preserve original spelling for display and detect collisions instead of overwriting facts. A project-membership ID adds the effective project and target context.
- An entity key includes language, membership, entity kind, qualified name and signature where supported. Keep distinct declarations or overloads through a declaration-site discriminator when a symbol key alone is not unique. One entity can retain multiple declaration sites under a supported merge rule, such as C# partial classes. Display labels and SQLite row IDs carry no semantic identity.
- An occurrence key includes membership, owning entity, operation and source span. Persist source and destination entities, the occurrence and evidence sites, grade and the rule version for a resolved edge. Separate locations remain separate even when endpoint names match. A known site with no compatible destination retains an unresolved record.
- Store half-open UTF-8 byte offsets against the exact indexed revision. Convert to one-based lines and UTF-8 byte columns using that revision's line map. Where normalization occurs, preserve a mapping to the original bytes. Record all relevant sites for a bridge, such as its declaration, binding, invocation and target. Projection of generated or embedded text uses a source map and attributes only ranges with a known origin.
- Version the SQLite schema separately from fact packets, readers and resolution rules. Cache content by a digest of bytes, dialect, grammar or backend identity and reader fact version. Context changes reuse syntax facts where compatible and invalidate binding. Resolver changes re-evaluate affected relation kinds. Unknown or incompatible versions require a supported migration or a rebuild. They never silently reuse differently interpreted facts.

## Language boundaries

These are proposed initial scopes for each candidate. A manifest name is an input to inspect statically only when explicitly supported. One file can have more than one context when its build target changes applicable rules.

| Language | Project or source boundary | Semantic boundary and evidence for a bridge |
| --- | --- | --- |
| C# | Project manifest, literal file membership and project references, with source-only context when no manifests exist | Typed calls and WCF contracts in supported patterns. A stored-procedure adapter uses explicit command type and command text. |
| T-SQL | Database snapshot, schema and batch, with statement-local aliases and CTEs | Direct object references use the selected database context. Statically restored dynamic names stay inferred. Temporary objects, unresolved synonyms and database choices need separate treatment. |
| JavaScript | Package root, file module mode and literal import or export paths | Runtime imports can bind exported JS or TS values under supported module rules. Computed import paths and bundler plugins require separate evidence. |
| TypeScript | Project configuration, module mappings and file dialect including TSX | Distinguish runtime imports from type-only references. Use supported configuration rules without evaluating tools. Erased declarations cannot confirm a runtime invocation. |
| Python | Package or selected source root and explicit import paths supported by the reader | Imports need a known package context. Native calls need an explicit registered extension or FFI declaration and a known compatible target. |
| Rust | Cargo package, workspace, targets, modules and selected configuration | Explicit extern ABI and export names can participate in a native bridge. Procedural macros, build script output and inactive configurations stay unavailable unless local artifacts are explicitly supplied. |
| Go | Module and package, using source files applicable to the selected target and modeled build constraints | Bind imports through the selected module context. A native bridge needs cgo declarations and compatible exported symbols. |
| Markdown | Document path, heading and fenced region | Start with searchable document structure. Code fences describe text and do not register runtime calls or declarations. A future contract adapter needs its own format and provenance rules. |
| Java | Module or build source set, package and supported static classpath metadata | Overloaded JVM symbols use owner and descriptor. Native linkage needs explicit declaration and a compatible JNI binding. |
| C | Translation unit under known include paths, defines and target | Keep declarations and definitions distinct and respect linkage. A foreign call needs a declared linkage name and compatible ABI and signature. |
| C++ | Translation unit, target and known header or module context | Track namespace and overload identities. Use explicit C linkage or a known compatible wrapper for a native bridge. Templates and conditional compilation are unresolved where the model cannot select them. |
| PHP | Package root, declared autoload mapping and literal include scope | Use supported namespace and callable rules. An extension or framework registration must identify the bridge. Computed includes or names may leave unresolved references. |
| Kotlin | JVM or other explicit target, module and source set | Java interoperability uses generated or statically derivable JVM owner and descriptor in supported cases. Unknown generated names and multiplatform target selection remain unresolved. |
| Swift | Package target, module and selected platform | A C or Objective-C bridge needs a known imported declaration and compatible linkage. Do not infer generated symbols from a matching Swift name. |
| R | Package, explicit namespace imports and exports, and a separately selected script context | A native bridge needs a registered routine, package and compatible signature where known. Computed names and non-standard evaluation remain outside the initial subset. |

## Bridge decisions

Resolve an inter-language occurrence using a registered bridge rule with evidence for both sides. A rule declares its required constraints. Typical constraints include direction, protocol or ABI, package or database, exported name, signature and target configuration. Evaluate those constraints before classifying the edge.

| Evidence and lookup result | Outcome |
| --- | --- |
| Explicit contract or binding, complete lookup scope for the rule, exactly one target meeting all required constraints | Confirmed edge with binding and target locations. |
| Explicit binding backs multiple compatible targets, or supports a concrete candidate while leaving a constraint or lookup scope incomplete | Inferred edges for those supported candidates with the unresolved constraint or ambiguity recorded. |
| Only a shared name, no explicit binding, incompatible candidates, or no concrete evidenced target | Unresolved occurrence, with no automatic connected edge. |

For a synthetic example, suppose `DemoDesktop/App.csproj` includes an adapter whose generated method sets `CommandType.StoredProcedure`, `CommandText = "shipping.ReleaseParcel"`, and maps `ParcelId` to `@ParcelId`. The project context selects the `WarehouseTest` database snapshot. Its SQL facts contain one procedure `shipping.ReleaseParcel @ParcelId int`, which updates `shipping.Parcels` using that parameter. The adapter fact retains the three binding sites and the SQL fact retains the declaration site and the update occurrence. With compatible parameter and database evidence the rule confirms the adapter-to-procedure edge. The SQL reader supplies a separate procedure-to-table write edge. With two supported snapshot candidates and an unselected database, show both evidenced procedure candidates as inferred. A method named `ReleaseParcel` with no stored-procedure binding supplies no bridge edge. Even a confirmed edge expresses source evidence rather than execution.

## Invalidation and consistency

Maintain reverse dependencies from outgoing sources to all candidate keys read by their rules, including empty buckets. Depend on the whole scoped candidate bucket, including candidates that lost a tie-break. Keys include language, project and symbol or bridge domain. Watch scope membership and lookup rules separately so configuration changes can reach previously invisible candidates.

Let `D₀` include changed occurrences, changed membership and every reader of a changed lookup key. Let `dependents(D)` include readers affected by changed results in `D`. Compute `Dᵢ₊₁ = Dᵢ ∪ dependents(Dᵢ)`. On a finite snapshot each strict expansion adds at least one occurrence, so at most the occurrence count of strict expansions is possible. A visited work queue takes `O(|D| + |dependencies traversed|)` for this closure with indexed adjacency and constant-time membership. Re-resolving those occurrences and maintaining the indexes have additional costs. The implementation still scans all eligible inputs. A [limited SQL refresh](sql-analysis.md#partial-sql-refresh) can skip materializing unrelated facts when declaration identities are stable.

1. Compare old and new file membership, emitted declarations, references and diagnostics. Removed or excluded files produce removals. Change sets include keys from the old and new versions, qualified and unqualified forms where applicable, and changes in effective visibility or compatibility. Re-read bytes when required to detect same-size edits.
2. Recompute outgoing facts of changed sources and of sources whose lookup or scope dependencies intersect the change set. Propagate through dependent scopes, constructor and inheritance resolution, generated mappings and bridge rules to a fixed point. Use a wider scope when exact dependencies are unavailable. A grammar or fact-version change invalidates only its reader cache, with graph invalidation crossing languages when its candidate facts change.
3. Remove incident links for deleted declarations. Resolve affected sources against the complete new candidate set and replace their outgoing edges, unresolved records and dependency keys together. Confirmed can become inferred when a second candidate appears. Missing can become confirmed when a declaration appears in a previously empty bucket. Deleting a candidate can reverse either result.
4. Commit fact, index, dependency and graph changes in one SQLite transaction. If a required file or manifest fails to read, roll back and retain the previous successful snapshot. A future reader may retain clearly isolated, valid occurrences from a damaged file only when it reports incomplete coverage, removes superseded facts and prevents damaged or missing evidence from confirming edges. A scanned scope with gaps cannot establish that no caller exists.

For a stable input snapshot, project interpretation and tool versions, incremental and clean rebuilds should produce identical normalized entity, occurrence, grade and evidence sets. The invariant is that every reused outgoing resolution reads unchanged facts and unchanged scoped candidate buckets. Re-evaluating every other occurrence against the new snapshot gives the same result as a clean rebuild if resolution is deterministic. Row IDs, retained SQLite pages and iteration order are excluded from equivalence. Compare source files against one stable revision during the test because a database transaction does not snapshot the filesystem.

## Onboarding and checks

1. **Pin and verify the syntax reader.** Check license, grammar ABI and upstream corpus. On Windows run a frozen, invented corpus that covers valid input, malformed boundaries, large files and exact spans. Record parse latency and peak working set separately from index performance.
2. **Discover projects and extract facts.** Compare declarations, imports, references and search spans against hand-checked fixtures with duplicate names, shared files, multiple project targets, exclusions and missing metadata. Include adversarial text that looks like code inside comments, strings or Markdown fences.
3. **Enable native resolution in a bounded subset.** Specify behavior for ambiguities, unsupported syntax and external dependencies. Verify exact edge, confidence and location sets. Cover additions, same-size edits, renames and deletions, configuration changes, syntax damage and rollback. Compare incremental with clean rebuilds, including successful refreshes where a query start disappears.
4. **Add one bridge at a time.** Require fixtures for explicit unique binding, compatible ambiguity, missing target, changed signature, same-name decoys, and ambiguous-to-confirmed transitions after deletion. Run both trace and impact against the same graph and assert no unexplained confirmed links in those fixtures. Document the bridge and coverage before advertising support.
5. **Measure utility separately.** A grammar loads successfully before it is eligible for extraction. Extraction passes before claiming project-aware resolution. Report the supported language pairs, contexts, operations and limits. Use end-to-end synthetic workloads and the project's separate evaluation criteria before expanding coverage.
