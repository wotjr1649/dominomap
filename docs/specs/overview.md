# Overview

dominomap will help developers follow a change across a desktop application and its database. Codex and Claude Code will call a local Rust command-line tool.

## Purpose

| Question | Planned command |
| --- | --- |
| Which screens depend on this column? | `dominomap impact Orders.ShipDate` |
| What happens when I cancel an order? | `dominomap trace CancelOrder` |
| Where is shipping handled? | `dominomap find Shipping` |

## Scope

- Start with C#, T-SQL, WinForms and DevExpress WinForms v20.2 or later.
- Follow buttons and menus through handlers, service calls and stored procedures to tables.
- Search names, labels, comments and procedure headers. Match Korean text across spacing differences and show the original spelling.

## Out of scope

- Defer grids and reports until the first evaluation passes.
- Leave out XAML, document analysis and remote integrations in the first version.

## Rules that always hold

- Analyze source locally without building or running the target or sending its contents elsewhere.
- Classify each link as confirmed, inferred or unresolved. Give a reason and a source location.
- Summarize exclusions, failed reads and missing definitions. A missing caller cannot prove that code is unused.
- Keep deployment evidence separate from source evidence.
