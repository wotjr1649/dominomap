# Contract: Connect buttons to procedures on common C# project shapes

## Goal
A developer can follow a button through a generated WCF client, its server and a database helper to the procedure and its tables, and back from a table. Each link that source does not settle is marked as inferred or unresolved with a reason.

## Done when
1. First analysis of a generated designer file with 8,000 calls takes time roughly proportional to its size, and stored facts are identical to the earlier build. Check: fact comparison on fixtures and a timing at three sizes.
2. `impact` finds a table that SQL names directly but no file defines. It says the definition is missing and marks links to it as inferred. A view is shown as a view whose content is not analyzed. Check: command tests for both, with and without a schema.
3. A call reaches its method when the type comes from a `using`, an enclosing namespace, an alias, a static receiver, a property, an inherited member or a cast. Several matching types stay inferred. A local name that hides a type is not followed as that type. Check: one `trace` test per form.
4. A generated client operation reaches its server when the contract action matches. It is confirmed only with one implementation and an argument difference explained by generated code. Otherwise it is inferred, and no matching action leaves it unresolved. Check: tests for each of the three results.
5. A procedure name in C# connects only when the value reaches a `SqlClient` command that the source executes, directly, through helpers or through a typed adapter. A name that is only assigned is not connected. Check: `trace` tests for each route and one negative test.
6. A DLL reference connects to a scanned project when exactly one has that assembly name, and the reason says so. Check: one unique and one ambiguous case.
7. Long results can be limited and continued, and the output gives the total and the next row. Check: joined pages equal the full result.
8. A refreshed database equals a fresh one after edits to any of these inputs, and the 94 SQL cases lose no match. Check: randomized comparison of at least 1,000 steps per pull request and the case comparison.
9. Three known losses are gone: a parameterless base constructor called without a written `base()`, a class method call hidden by a same-name local function in an inner block, and damaged literal SQL missing from the unread count. Check: one test each that fails on the earlier build.
10. One invented example runs from button to table and back across all these parts. Check: an end-to-end test in both directions.

## Out of scope
- Nested types, `using static`, `global using`, runtime overrides, interface dispatch and event handlers other than clicks.
- Endpoint configuration, triggers, the content of views and database providers other than `SqlClient`.
- Reading encodings other than UTF-8 or several source roots.

## Decisions
The owner decided on 2027-01-01:
- Fix these gaps before comparing the tool with plain search, because that comparison runs only once.
- Show tables without a definition, because requiring definition files would leave missing ones unfindable.
- Treat a matching WCF action with one implementation as confirmed. The source names the contract explicitly, although the endpoint address is not read.
- Connect a procedure name only at a visible execution, so text that merely equals a name creates no link.
- Name views separately, because their definition exists.
- Accept unique DLL references and add paging, so long paths stay usable in an assistant.

Technical choices:
- Store only strings shaped like a SQL object name. Connection strings and other secrets must not enter the database.
- Keep every candidate name that a call could resolve to, so a new or deleted type refreshes its callers.

## Risks and undo
- Wrong links are the main risk: equal contract names in unrelated services, a DLL built elsewhere, or a helper that changes its command. Reasons name the evidence so a reader can check it.
- Partial refresh can miss an affected caller. The randomized comparison is the check for it.
- Databases are analyzed again after an update, and results get longer.
- Undo by reverting the pull request and deleting the local database. No effect is irreversible.
