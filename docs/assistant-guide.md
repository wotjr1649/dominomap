# Using dominomap with Codex and Claude Code

Use the same source root, database and exclusion list throughout a question. Start with the command that matches the question. Add `--details` for file and line evidence.

| Question | Starting command |
| --- | --- |
| Where does the order screen define the Save button? | `dominomap find "주문저장"` |
| What can happen when I click Save order? | `dominomap trace "주문 저장"` |
| Which screens could a change to the orders table affect? | `dominomap impact Orders` |

Use search matches to locate code. A comment alone cannot establish a call. Check the original file and line before choosing between duplicate names. Supply `--at FILE:LINE` for a specific button or table.

Before answering, check other callers, branch conditions, early exits, arguments and the actual read or write targets. Distinguish screen updates and notifications from stored changes. Cite the supporting locations and separate confirmed links, inferred candidates and unresolved steps.

A table marked `table definition not found` is known only from the SQL that names it, so a misspelled name or a synonym looks like a table. A view's content is not analyzed, and neither are triggers. `impact` on a table can therefore miss callers that use it through them.

State what was excluded or unreadable, including any `unread SQL parts` in the summary. Those files can hide callers, tables or writes. A missing caller does not prove the code is unused. Treat deployment-list entries as separate evidence. Source analysis cannot establish which branch ran or whether a notification arrived.
