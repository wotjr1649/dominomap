# Overview

dominomap will help developers follow a change across a desktop application and its database. Codex and Claude Code will call a local Rust command-line tool.

## Purpose

| Question | Command | Availability |
| --- | --- | --- |
| Which buttons use a table? | `dominomap impact Orders` | Order, inventory and shipping examples |
| Which reads or writes can a button trigger? | `dominomap trace "주문 저장"` | Order, inventory and shipping examples |
| What refreshes after a dialog closes? | `dominomap trace "배송 편집"` | Shipping example |
| Which button reads a table named in a SQL string? | `dominomap impact StockLive` | Warehouse example |
| Where is the save button defined? | `dominomap find "주문저장"` | Order example |

## Scope

- Start with C#, T-SQL, WinForms and DevExpress WinForms v20.2 or later.
- Follow buttons and menus through handlers, service calls and stored procedures to [tables and views](#tables-without-a-definition-and-views). Keep every handler registered for a click, including an inline lambda.
- Follow calls inside lambdas and local functions as inferred links because the source does not show that they run. A local function hides a method of the same name only inside the block that declares it.
- If a receiver's type is unknown and a scanned method has the called name, record an unresolved step with the receiver and location. Leave out a call that matches no scanned method.
- Keep each call site's arguments, branch conditions and early exits separate. Follow constructor arguments and the caller's return checks. Opening a dialog does not imply a click inside it.
- Follow `base(...)` and `this(...)` initializers and the calls in their arguments, before the constructor body. An instance constructor without an initializer calls the parameterless base constructor in the same way. Where an instance constructor matches, these calls and `new` link to it. A static constructor of the class is then linked only as inferred, because it runs at most once, and is shown with `static` after its name. Without a matching instance constructor, the static one is linked like any other. A class that declares no constructor is not followed to its base, neither when it is created nor when a derived constructor calls it. A constructor that takes nothing, writes nothing and only creates objects is listed when something can be followed through it.
- A `base(...)` call without a matching constructor is an unresolved step when a scanned constructor with the base's simple name could answer it: any such constructor if arguments are passed, otherwise a parameterless one. Other base calls add nothing, so a base outside the sources stays quiet.
- Distinguish notification calls from state writes. Record the receiver and the source location without assuming delivery.
- Follow procedure calls and identify the fixed parts of batches passed to `EXEC` or `sp_executesql`. Keep known and unknown targets from the same statement separate.
- Search names, labels, comments and procedure headers. Match Korean text across spacing differences and show the original spelling.

## Project structure

The [multilingual design](../multilingual-architecture.md) describes proposed extension interfaces and evidence rules. The current implementation covers C# and T-SQL. Its [scale tests](../scale-benchmark.md) exercise a SQL-heavy synthetic workload.

Every query reads and hashes the full content of each eligible file. File size, timestamps and other metadata never stand in for that check. [Up to eight threads](../scan-refresh.md#how-the-scan-works) share the work, counting the calling thread.

Scan `.cs`, `.csproj` and `.sql` under the source root. Use literal `Compile Include` paths for project membership. SDK projects and projects without an explicit file list also include files under the nearest project directory. Shared files keep one context per project. Merge partial classes within that context. A button and its click handler can be in another part than its caption. A caption set in a file that declares or wires the button wins over one from another file. Among equals, the file that sorts last by path wins.

The index stores button captions in the local database as plain text. In a partial class it also stores the captions of controls that the file does not declare as a field, since only the merged class shows whether they are buttons. This includes text assigned to a property, a local variable or a nested name such as `a.b.Text`. It does not store the caption of a control that the file declares as a field with a type other than a button and does not wire to a click. Such a control wired only in another file loses its caption, menu items included.

A project file must be well-formed enough to trust: one root, matching and closed tags, quoted attributes and closed comments, CDATA sections and processing instructions. The check does not validate entity references.

Use direct `ProjectReference` paths to resolve cross-project calls. The [project tests](../../tests/projects.rs) show how adding a second reference can turn a single match into two inferred candidates. The scanner does not evaluate solution files, MSBuild imports, conditions, variables or wildcards.

Without project files, treat C# files as one source-only project. When project files are present, keep C# files outside their membership searchable with project status `unverified`. Leave those files out of call paths.

For edits and deletions limited to C# and project inputs, [select affected classes](../class-refresh.md) inside the old and new connected project groups. Identify classes by project and qualified type name. Refresh declarations that share a file or form one partial class together. Reconnect affected callers and use other required method declarations as read-only destinations. Reuse stored SQL declarations.

Cache constructor call names, method names, declared class names, `using` directives, possible receiver types including those that casts write, member types, bases and method declarations by content in SQLite. Class summaries store each distinct directive list of a file once. Read-only dependencies supply method declarations without loading their bodies. Fill missing summaries from saved facts when needed. Select callers through every name that a written type could stand for, so a changed type, directive or member reaches files that were not edited. Compare the full graph on mixed SQL changes, added paths, a namespace that appears or disappears, or a change in the global set of constructed and listed base names. The same applies when a project reference shows or hides a namespace, a type becomes or stops being `public`, a `file` type appears or disappears, or a project gains or loses `InternalsVisibleTo`. Do the same when a method name appears or disappears and a call uses it on an unknown receiver, since that changes an unchanged caller. The same applies when a constructor that a `base(...)` call could answer to appears or disappears, or a constructor that only creates objects gains or loses something to follow.

For eligible C# edits, [narrow the selected classes to methods](../method-refresh.md#method-selection). A body-only edit updates its outgoing links. A declaration change also rechecks callers of the old and new names, including unresolved calls and all overload candidates. SQLite stores possible receiver types and called names per method. Keep the class plan when declarations or evidence cannot be separated safely.

For an unchanged ordinary caller, [rebind only calls to affected declarations](../fanout-refresh.md#call-selection). Preserve other calls in the same method, including calls on the same line. Share overload selections only for equivalent lookups within one refresh. Emit evidence and row state separately for each call.

## Type names and receivers

Look up a type name as C# does, from the namespace around the code outwards. At each level, the types and namespaces declared there come first, then the aliases and `using` directives written at that level. Directives at the top of a file belong to the outermost level and apply to that file only. Each block of a partial class uses the directives around it, also when one file holds several blocks. A dotted name can start at an enclosing namespace, and `global::` starts at the root. These rules cover receivers, base classes, constructors, WCF contracts and adapters.

A type is its namespace, its name and its number of type parameters, so `Box` and `Box<T>` are different types. Reports write the second as `Box<>`. A type of another project is visible only when some part of it is declared `public`. Where its project declares `InternalsVisibleTo` in a source file or the project file, an internal type is visible too, and a link to it is inferred and says `an internal type of another project`. The friend's name is not checked. A `file` type is visible only in its own file, and its methods are candidates only there. `file` types of one name in different files, and a `file` type and an ordinary type of one name, are separate types.

Types that match at the same level give inferred links marked `several types match`. Among types of one full name, the caller's own project comes before its references. The type of a member is looked up as the project that declares the member sees it.

A receiver takes the declared type of a local, a parameter, or a field or property of the class. A primary constructor parameter counts as a private field. A receiver can also take the type of a field or property that a scanned base lets derived classes see. `Type.Method()` follows a static method, and `Type.Member.Method()` needs a static field or property that the caller can see. A private method or constructor is a candidate only inside its type, and a protected one there and in derived types. A `new` whose constructors are kept away by this, or by an internal type, is an unresolved step.

A name that the class or the method declares is not read as a type. This includes members, nested types, type parameters and the names that `foreach`, `catch`, `using`, patterns, `out var`, lambdas, queries and deconstruction introduce. Such a name counts only where C# lets it be seen, so one that a lambda, a local function, a loop, `catch` or an inner block declares does not hide a type elsewhere in the method. An explicit interface implementation declares no name that could hide one. A type parameter of a method or local function counts only inside it. A derived type takes the nested types of its base, not its type parameters. A base class outside the sources could declare the name too. A static call from a class that has an unscanned base class is therefore inferred and says so. It stays confirmed when the name starts with a namespace or `global::`.

An interface cannot give a class a member, and its nested types do not hide a name there. An interface takes both from the interfaces that it extends. Whether a scanned type is an interface follows from its declaration. A C# base list names a class first, so later entries are interfaces. The first entry counts as an interface when its name is `I` and a capital letter, as in `IDisposable`. A class named that way, such as `IOHandler`, is wrongly taken for an interface.

Nested types, `using static`, `global using` and `new Box<T>()` written without a namespace are not followed. Only scanned types take part, so a scanned type can be chosen where the compiler would take one of the same name from a library.

### Inherited methods and casts

A receiver takes the type that a cast or `as` writes, also through parentheses, around `this` or around `base.Channel`. A call on a cast to a type outside the sources is reported, as unresolved, only where a scanned method has the called name.

When the receiver's type has no method that matches, lookup follows its scanned base classes, or the interfaces that an interface extends, and takes the nearest declaration that does. This covers calls on a receiver, static calls through a derived type name and calls without a receiver. `base.` starts above the current class and passes over its members. A private method is reached only inside its type, and a protected one there and in derived types.

- A nearer method hides a farther one with the same parameters, and a nearer method that takes the arguments wins over a better match farther away. The type arguments that a base list writes replace the type parameters of the base before parameters are compared.
- An override runs in place of the method that it overrides.
- A nearer event, or a field or property of a delegate type, ends the search because C# calls it instead. A scanned type is read for what it declares. Of the types outside the sources, `Action` and `Func` are known to be delegates.
- A call that writes type arguments takes only a method with as many type parameters. Type arguments are not inferred, so a method with type parameters is not certain to take a call that writes none.
- An `int` argument also matches a `uint` or `ulong` parameter, because C# converts a constant that fits and constants are not told apart.

A link found in a base is inferred, with the reason, when the argument types cannot show that a nearer method takes the call, a nearer method has optional or `params` parameters or may hide it through a type argument, a nearer member has a type that may be a delegate, such as `dynamic` or an unknown type outside the sources, several scanned types can be the base, or a base outside the sources sits in between. When nothing matches and a base is outside the sources, the step is unresolved and says that the base may declare the name.

An explicit interface implementation such as `Response IOrders.Save(Request request)` is listed with its interface, as `OrderClient.IOrders.Save`. No receiver of the class type links to it. A generated client that casts itself, `((IOrders)(this)).Save(request)`, reaches the contract operation.

A link names the method that the written type declares or inherits. An override in a derived class can replace it at run time and is not followed, just as for a call on `this`. Interface dispatch is not followed either.

## Search and output

All three commands share one local index. Ignore whitespace and ASCII letter case for matching. `find` accepts substrings and ranks exact names and labels before partial matches and documentation. For comments and procedure headers, cache ranges in the source and display only the matched words with their original spacing. Search hits establish locations only.

`trace` requires a complete button label. `impact` accepts a complete table name with or without its schema. An ambiguous start requires a more specific name or `--at FILE:LINE` using the source-relative path and one-based line. When several tables answer to a name, `impact` lists the arguments that reach each of them, including a table without a definition. A shared button can also be addressed as `"[App.csproj] Save"`.

Each command prints a summary. For `trace` and `impact` it counts the tables on the reported paths that no file defines as `tables without definition N`. With `--details`, one tab-separated table follows. Search rows show the match, kind, basis, project, file and line. Path rows show the endpoints, confidence, reason, file and line. Exclusion details go to standard error. A file that cannot be read or decoded, or a C# or project file that cannot be parsed, aborts the refresh and preserves the last successful index. Missing definitions appear as unresolved steps on the affected paths.

A damaged SQL file does not abort the refresh. What could be read stays in the index, and the summary line of all three commands counts the rest as `unread SQL parts N`. With `--details`, standard error lists each part with its reason, file and line. The count covers every SQL file under the source root because a lost statement can belong to any path.

## Local lists

- `--exclude FILE` reads one root-relative path per line. A directory excludes its whole subtree. A file excludes only itself, including when it is a project file. To exclude a project directory, list the directory. Hidden directories, symbolic links and build or dependency directories are skipped automatically.
- `--deployment TSV` reads three tab-separated columns in order. Supply a version or date, an executable name and a root-relative project path. The optional header is `version`, `executable`, `project`. A match shows the executable and list row. Missing entries stay unverified. The list does not filter results or change confidence.

Both lists use UTF-8. Pass the same exclusion file to all three commands for a consistent scope.

## SQL evidence

Tree-sitter is the default SQL reader. Use `--sql-parser legacy` to select the legacy reader for comparison. Both readers use the same fact format and graph. The Tree-sitter grammar and checker come from the same v2.10.0 revision. The Tree-sitter reader uses `tree_check::dynamic_sql` to map literal batches and shares variable-flow analysis with the legacy reader. CI and the diagnostic example also call `tree_check::inspect`. A damaged statement does not trigger automatic reanalysis with the other reader. See the [SQL reader design](../sql-analysis.md).

When a file has a syntax error, the Tree-sitter reader reads it again one `GO` batch at a time so the damage stays in its batch. Each damaged line is one unread part. A procedure that starts on or before that line in the same batch also shows it as an unresolved step, and a damaged `CREATE TABLE` still declares its table. Damaged SQL in a literal that a procedure executes is also an unread part, counted by its line in the file, unless part of that text is built at run time. Branches are combined without reading their conditions, so the count can include a combination that never runs. Where pieces are joined into one line of SQL, that line is counted where its first piece starts. The legacy reader has no syntax check and reports no unread parts.

Use the execution line for a reconstructed dependency and list the lines that supplied the text. A unique direct reference is confirmed. Names assembled from literals or variables remain inferred. If an input supplies any part of an object name, report the gap without connecting the known prefix to a table.

Keep the variable assignments of each branch together. A `WHILE` body may run any number of times, including none. A `SELECT` from rows, `UPDATE ... SET` or `FETCH ... INTO` may leave a variable unchanged, so keep its earlier value as one possibility. An assignment that cannot be read makes the variable unknown on that path. The prototype limits expansion to 8 MiB per expression, tracks up to 32 alternative variable states and handles nesting up to 24 levels. Beyond the state limit, keep only values shared by all paths.

### Tables without a definition and views

Definitions are the `CREATE TABLE`, `CREATE VIEW` and `ALTER VIEW` statements of the SQL files. A `CREATE TABLE` inside a procedure defines nothing for the default reader, while the legacy reader counts it. A table that a stored procedure reads or writes by name still appears without a definition, so `impact` can start from it. Every link to such a table is inferred and says `table definition not found`.

- Each schema-qualified name is one table, compared without case. It is shown with the spelling that sorts first among all references, and `find` locates it at the first reference by file and line.
- A name without a schema refers to every table that shares its last part, defined or not, and several give inferred candidates. It stands alone only when no such table has a schema.
- A `dbo` name can mean a definition written without a schema. That link is inferred and says `definition names no schema, dbo assumed`. `impact` finds such a definition by the `dbo` name too.
- A name recovered from dynamic SQL follows the same rules, and only when the whole name is fixed text.

A view is listed by name and its links say `view content not analyzed`. The tables it reads are not linked through it. Several statements of one view name, such as `CREATE VIEW` and a later `ALTER VIEW`, are one view located at the first of them by file and line.

The legacy reader takes a reserved word as a table name only when it is bracketed or quoted. It reports a `MERGE` action and a write through a rowset function as unresolved writes, and reads no table from a foreign key action or a permission list.

Temporary tables, table variables and common table expressions are left out. A write through a common table expression that the reader cannot follow is an unresolved step. Without a definition of that name, a system catalog object and a name in another database or server are unresolved steps that say which they are.

## Out of scope

- Do not analyze the content of views or triggers. A table named only there has no node.
- Defer grids and reports until the first evaluation passes.
- Leave out XAML, document analysis and remote integrations in the first version.

## Rules that always hold

- Analyze source locally without building or running the target or sending its contents elsewhere.
- Classify each link as confirmed, inferred or unresolved. Give a reason and a source location.
- Summarize exclusions, failed reads, unread SQL parts and missing definitions. A missing caller cannot prove that code is unused.
- Keep deployment evidence separate from source evidence.
