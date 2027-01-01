//! Tables that SQL names but no file defines, views and names that are not local tables.
//! All inputs are invented.
use std::{collections::BTreeMap, fs, path::Path, process::Command};

use rusqlite::Connection;
use tempfile::{TempDir, tempdir};

const BUTTON: &str = "창고 재고 확인";
const LOOKUP: &str = include_str!("fixtures/dynamic/StockLookup.cs");
const READERS: [&str; 2] = ["tree-sitter", "legacy"];
const MISSING: &str = "table definition not found";
const VIEW: &str = "view content not analyzed";

fn project(files: &[(&str, &str)]) -> TempDir {
    let dir = tempdir().unwrap();
    for (name, text) in files {
        fs::write(dir.path().join(name), text).unwrap();
    }
    dir
}

fn cli(root: &Path, db: &str, reader: &str, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_dominomap"))
        .current_dir(root)
        .args(args)
        .args(["--details", "--db", db, "--sql-parser", reader])
        .output()
        .unwrap();
    let mut text = String::from_utf8(output.stdout).unwrap();
    text += &String::from_utf8(output.stderr).unwrap();
    (output.status.success(), text)
}

fn ok(root: &Path, reader: &str, args: &[&str]) -> String {
    let (success, text) = cli(root, &format!("{reader}.sqlite3"), reader, args);
    assert!(success, "{args:?}: {text}");
    text
}

fn rows<'a>(report: &'a str, from: &str, to: &str) -> Vec<Vec<&'a str>> {
    report
        .lines()
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .filter(|f| f.len() == 6 && f[0] == from && f[1] == to)
        .collect()
}

#[track_caller]
fn link(report: &str, from: &str, to: &str, confidence: &str, state: &str) {
    let found = rows(report, from, to);
    assert!(
        found.iter().any(|f| f[2] == confidence
            && (state.is_empty() && !f[3].contains(MISSING) && !f[3].contains(VIEW)
                || !state.is_empty() && f[3].contains(state))),
        "no {confidence} {from} -> {to} [{state}] in:\n{report}"
    );
}

fn absent(root: &Path, reader: &str, name: &str) {
    let (success, text) = cli(
        root,
        &format!("{reader}.sqlite3"),
        reader,
        &["impact", name],
    );
    assert!(
        !success && text.contains("table not found"),
        "{name}: {text}"
    );
}

#[test]
fn a_table_without_a_definition_is_found_with_and_without_a_schema() {
    for reader in READERS {
        let dir = project(&[
            ("StockLookup.cs", LOOKUP),
            (
                "Procs.sql",
                "CREATE PROC dbo.LookupStock AS\nSELECT id FROM Bins;\nUPDATE dbo.Stock SET qty = 1;\nEXEC(N'DELETE FROM dbo.Lots');\n",
            ),
        ]);
        let root = dir.path();
        let trace = ok(root, reader, &["trace", BUTTON]);
        link(&trace, "dbo.LookupStock", "Bins", "inferred", MISSING);
        link(&trace, "dbo.LookupStock", "dbo.Stock", "inferred", MISSING);
        link(&trace, "dbo.LookupStock", "dbo.Lots", "inferred", MISSING);
        assert!(trace.contains("| tables without definition 3 |"), "{trace}");
        assert!(
            trace.contains("unresolved 0 | missing definitions 0"),
            "{trace}"
        );
        for name in ["Bins", "dbo.Stock", "stock", "dbo.Lots", "lots"] {
            let impact = ok(root, reader, &["impact", name]);
            assert!(
                impact.contains("| tables without definition 1 |"),
                "{impact}"
            );
            assert!(
                impact.contains(MISSING) && impact.contains(BUTTON),
                "{impact}"
            );
        }
        // The location is the first statement that names the table.
        let find = ok(root, reader, &["find", "stock"]);
        assert!(
            find.contains("dbo.Stock\ttable without definition\texact\t\tProcs.sql\t3"),
            "{find}"
        );
    }
}

#[test]
fn an_unqualified_reference_joins_the_qualified_name_in_any_file_order() {
    for reader in READERS {
        let dir = project(&[
            ("A.sql", "CREATE PROC dbo.Short AS SELECT id FROM ORDERS;"),
            (
                "B.sql",
                "CREATE PROC dbo.Long AS SELECT id FROM dbo.orders;",
            ),
            (
                "C.sql",
                "CREATE PROC dbo.Again AS SELECT id FROM DBO.Orders;",
            ),
        ]);
        let impact = ok(dir.path(), reader, &["impact", "Orders"]);
        // One node, spelled the same whichever file is read first.
        for procedure in ["dbo.Short", "dbo.Long", "dbo.Again"] {
            link(&impact, "DBO.Orders", procedure, "inferred", MISSING);
        }
        assert!(
            impact.contains("| tables without definition 1 |"),
            "{impact}"
        );
    }
}

#[test]
fn several_schemas_stay_several_inferred_candidates() {
    for reader in READERS {
        let dir = project(&[
            ("StockLookup.cs", LOOKUP),
            (
                "Procs.sql",
                "CREATE PROC dbo.LookupStock AS\nSELECT id FROM sales.Orders;\nSELECT id FROM archive.Orders;\nDELETE FROM Orders;\n",
            ),
        ]);
        let root = dir.path();
        let trace = ok(root, reader, &["trace", BUTTON]);
        assert_eq!(
            rows(&trace, "dbo.LookupStock", "sales.Orders").len(),
            2,
            "{trace}"
        );
        assert_eq!(
            rows(&trace, "dbo.LookupStock", "archive.Orders").len(),
            2,
            "{trace}"
        );
        assert!(
            trace.contains("confirmed 2 | inferred 4 | unresolved 0")
                || trace.contains("| inferred 4 |"),
            "{trace}"
        );
        assert!(trace.contains("| tables without definition 2 |"), "{trace}");
        let (success, text) = cli(
            root,
            &format!("{reader}.sqlite3"),
            reader,
            &["impact", "Orders"],
        );
        assert!(!success && text.contains("ambiguous table"), "{text}");
        link(
            &ok(root, reader, &["impact", "sales.Orders"]),
            "sales.Orders",
            "dbo.LookupStock",
            "inferred",
            MISSING,
        );

        // A defined schema and an undefined one are two candidates too.
        fs::write(
            root.join("Tables.sql"),
            "CREATE TABLE sales.Orders(id int);",
        )
        .unwrap();
        let trace = ok(root, reader, &["trace", BUTTON]);
        link(&trace, "dbo.LookupStock", "sales.Orders", "confirmed", "");
        link(
            &trace,
            "dbo.LookupStock",
            "archive.Orders",
            "inferred",
            MISSING,
        );
        link(&trace, "dbo.LookupStock", "sales.Orders", "inferred", "");
        assert!(trace.contains("| tables without definition 1 |"), "{trace}");
    }
}

#[test]
fn a_dbo_reference_may_mean_a_definition_written_without_a_schema() {
    for reader in READERS {
        let dir = project(&[
            ("Tables.sql", "CREATE TABLE Orders(id int);"),
            (
                "Procs.sql",
                "CREATE PROC dbo.Read AS SELECT id FROM dbo.Orders;\nSELECT id FROM Orders;",
            ),
        ]);
        let impact = ok(dir.path(), reader, &["impact", "Orders"]);
        link(&impact, "Orders", "dbo.Read", "inferred", "");
        link(&impact, "Orders", "dbo.Read", "confirmed", "");
        assert!(!impact.contains("tables without definition"), "{impact}");
    }
}

#[test]
fn a_view_is_named_as_a_view_whose_content_is_not_analyzed() {
    for reader in READERS {
        let dir = project(&[
            ("StockLookup.cs", LOOKUP),
            (
                "Views.sql",
                "CREATE VIEW dbo.Active AS SELECT id FROM dbo.Hidden;\nGO\nALTER VIEW Older AS SELECT 1 AS id;\nGO\nCREATE OR ALTER VIEW sales.Unused AS SELECT 1 AS id;\n",
            ),
            (
                "Procs.sql",
                "CREATE PROC dbo.LookupStock AS\nSELECT id FROM dbo.Active;\nSELECT id FROM Older;\n",
            ),
            // A later script restates a view, which is still one view.
            ("ZPatch.sql", "ALTER VIEW DBO.ACTIVE AS SELECT 2 AS id;\n"),
        ]);
        let root = dir.path();
        let trace = ok(root, reader, &["trace", BUTTON]);
        link(&trace, "dbo.LookupStock", "dbo.Active", "confirmed", VIEW);
        link(&trace, "dbo.LookupStock", "Older", "confirmed", VIEW);
        assert!(
            !trace.contains("Hidden") && !trace.contains("tables without definition"),
            "{trace}"
        );
        assert!(trace.contains("| unresolved 0 |"), "{trace}");
        for name in ["dbo.Active", "Active", "Older"] {
            let impact = ok(root, reader, &["impact", name]);
            assert!(impact.contains(VIEW) && impact.contains(BUTTON), "{impact}");
        }
        let unused = ok(root, reader, &["impact", "sales.Unused"]);
        assert!(
            unused.contains(&format!("scanned sources | {VIEW}")),
            "{unused}"
        );
        absent(root, reader, "dbo.Hidden");
        let find = ok(root, reader, &["find", "active"]);
        assert!(
            find.contains("dbo.Active\tview, content not analyzed\texact\t\tViews.sql\t1"),
            "{find}"
        );
    }
}

#[test]
fn names_that_are_not_local_tables_are_not_listed_as_tables() {
    let sql = "CREATE PROC dbo.LookupStock AS
DECLARE @rows TABLE (id int);
SELECT id INTO #work FROM @rows;
SELECT id FROM #work;
INSERT INTO [#quoted] VALUES (1);
SELECT id FROM [#quoted];
WITH recent AS (SELECT 1 AS id), older AS (SELECT id FROM recent) SELECT id FROM older;
SELECT name FROM sys.objects;
SELECT name FROM INFORMATION_SCHEMA.TABLES;
SELECT name FROM sysobjects;
SELECT name FROM Other.dbo.Remote;
SELECT name FROM Box.Other.dbo.Far;
DECLARE pick CURSOR FOR SELECT 1 FOR UPDATE OF id
OPEN pick
FETCH NEXT FROM pick
UPDATE STATISTICS Measured
EXEC(N'WITH inner_cte AS (SELECT 1 AS id) SELECT id FROM inner_cte, sys.columns');
";
    // Brackets do not make a temporary table a definition.
    let script = "CREATE TABLE [#made] (id int);";
    for reader in READERS {
        let dir = project(&[
            ("StockLookup.cs", LOOKUP),
            ("Procs.sql", sql),
            ("Made.sql", script),
        ]);
        let root = dir.path();
        let trace = ok(root, reader, &["trace", BUTTON]);
        assert!(
            !trace.contains("tables without definition"),
            "{reader}: {trace}"
        );
        for name in [
            "#work",
            "#quoted",
            "#made",
            "recent",
            "older",
            "inner_cte",
            "pick",
            "OF",
            "STATISTICS",
            "Measured",
            "sys.objects",
            "sys.columns",
            "INFORMATION_SCHEMA.TABLES",
            "sysobjects",
            "Other.dbo.Remote",
            "Box.Other.dbo.Far",
            "Remote",
            "Far",
        ] {
            absent(root, reader, name);
        }
        for name in [
            "sys.objects",
            "sys.columns",
            "INFORMATION_SCHEMA.TABLES",
            "sysobjects",
        ] {
            assert!(
                trace.contains(&format!("System catalog object {name} |")),
                "{reader}: {trace}"
            );
        }
        for name in ["Other.dbo.Remote", "Box.Other.dbo.Far"] {
            assert!(
                trace.contains(&format!("Table in another database or server: {name} |")),
                "{reader}: {trace}"
            );
        }
        for hidden in ["#work", "#quoted", "recent", "older", "inner_cte", "pick"] {
            assert!(
                !trace.split(['\t', ' ', '\n']).any(|word| word == hidden),
                "{reader} {hidden}: {trace}"
            );
        }
    }
}

#[test]
fn a_write_through_a_common_table_expression_stays_visible() {
    for reader in READERS {
        let dir = project(&[
            ("StockLookup.cs", LOOKUP),
            (
                "Procs.sql",
                "CREATE PROC dbo.LookupStock AS\nWITH old AS (SELECT id FROM dbo.A, dbo.B)\nDELETE FROM old;\n",
            ),
        ]);
        let trace = ok(dir.path(), reader, &["trace", BUTTON]);
        assert!(
            trace.contains("Cannot resolve the write target to a single table"),
            "{reader}: {trace}"
        );
    }
}

// The legacy reader does not read MERGE. Its UPDATE action must not disappear,
// and a foreign key's ON UPDATE SET writes nothing.
#[test]
fn a_merge_update_the_legacy_reader_cannot_follow_stays_unresolved() {
    let reason = "Cannot resolve the write target to a single table";
    for (body, unread) in [
        (
            "MERGE dbo.Items AS t USING dbo.Feed AS s ON t.id = s.id\nWHEN MATCHED THEN UPDATE SET t.qty = s.qty;",
            true,
        ),
        (
            "ALTER TABLE dbo.Lines ADD FOREIGN KEY (id) REFERENCES dbo.Items (id) ON UPDATE SET NULL;",
            false,
        ),
    ] {
        let sql = format!("CREATE PROC dbo.LookupStock AS\n{body}\n");
        let dir = project(&[("StockLookup.cs", LOOKUP), ("Procs.sql", &sql)]);
        let trace = ok(dir.path(), "legacy", &["trace", BUTTON]);
        assert_eq!(trace.contains(reason), unread, "{trace}");
    }
    // Several actions on one line are one unresolved step.
    let sql = "CREATE PROC dbo.LookupStock AS
MERGE dbo.Items AS t USING dbo.Feed AS s ON t.id = s.id WHEN MATCHED THEN UPDATE SET a = 1 WHEN NOT MATCHED THEN INSERT (id) VALUES (s.id) WHEN NOT MATCHED BY SOURCE THEN DELETE;
";
    let dir = project(&[("StockLookup.cs", LOOKUP), ("Procs.sql", sql)]);
    let trace = ok(dir.path(), "legacy", &["trace", BUTTON]);
    assert_eq!(trace.matches(reason).count(), 1, "{trace}");
}

type State = (Vec<String>, BTreeMap<String, usize>);

// Nodes and edges by what they say, independent of row IDs.
fn state(db: &Path) -> State {
    let db = Connection::open(db).unwrap();
    let text = |sql: &str| -> Vec<String> {
        db.prepare(sql)
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let mut nodes = text("SELECT kind||' '||name||' '||file||':'||line FROM nodes");
    nodes.sort();
    let mut edges = BTreeMap::new();
    for edge in text(
        "SELECT f.kind||' '||f.name||' -> '||coalesce(t.kind||' '||t.name,'?')||' '||e.file||':'
                ||e.line||' '||e.reason||' '||e.confidence
         FROM edges e JOIN nodes f ON f.id=e.from_id LEFT JOIN nodes t ON t.id=e.to_id",
    ) {
        *edges.entry(edge).or_insert(0) += 1;
    }
    (nodes, edges)
}

#[test]
fn refreshed_tables_match_a_new_database_after_every_kind_of_edit() {
    let keep = "CREATE PROC dbo.Keep AS SELECT id FROM dbo.Anchor;";
    let caller = |body: &str| format!("CREATE PROC dbo.Edit AS\n{body}\n");
    let steps: &[(&str, Option<&str>)] = &[
        // A first and a last reference.
        ("Edit.sql", Some("SELECT id FROM Orders;")),
        (
            "Edit.sql",
            Some("SELECT id FROM Orders;\nSELECT id FROM dbo.Extra;"),
        ),
        ("Edit.sql", Some("SELECT id FROM Orders;")),
        // The spelling that names the node changes, here and in another file.
        ("Edit.sql", Some("SELECT id FROM ORDERS;")),
        ("Edit.sql", Some("SELECT id FROM orders;")),
        // A schema appears, which unchanged unqualified references follow.
        ("Edit.sql", Some("SELECT id FROM sales.Orders;")),
        (
            "Edit.sql",
            Some("SELECT id FROM sales.Orders;\nSELECT id FROM archive.Orders;"),
        ),
        ("Edit.sql", Some("SELECT id FROM SALES.ORDERS;")),
        ("Edit.sql", Some("SELECT id FROM Items;")),
        // Definitions and views.
        ("Tables.sql", Some("CREATE TABLE dbo.Items(id int);")),
        (
            "Edit.sql",
            Some("SELECT id FROM Items;\nSELECT id FROM dbo.Items;"),
        ),
        (
            "Tables.sql",
            Some("CREATE VIEW dbo.Items AS SELECT 1 AS id;"),
        ),
        // Another file restates the view, and then either file goes.
        ("Again.sql", Some("ALTER VIEW dbo.Items AS SELECT 2 AS id;")),
        (
            "Tables.sql",
            Some("CREATE VIEW dbo.Items AS SELECT 3 AS id;"),
        ),
        ("Again.sql", None),
        ("Again.sql", Some("ALTER VIEW dbo.Items AS SELECT 2 AS id;")),
        ("Tables.sql", Some("CREATE TABLE Items(id int);")),
        ("Again.sql", None),
        ("Edit.sql", Some("SELECT id FROM dbo.Items;")),
        ("Tables.sql", Some("CREATE TABLE sales.Orders(id int);")),
        ("Tables.sql", None),
        (
            "Edit.sql",
            Some("SELECT id FROM sys.objects;\nSELECT id FROM #t;"),
        ),
        ("Edit.sql", Some("SELECT id FROM dbo.Orders;")),
        // The file holding the only reference to a name goes.
        ("Other.sql", None),
        ("Edit.sql", None),
    ];
    for reader in READERS {
        let other = "CREATE PROC dbo.Short AS SELECT id FROM Orders;\nGO\nCREATE PROC dbo.Low AS SELECT id FROM dbo.Anchor;";
        let dir = project(&[
            ("Keep.sql", keep),
            ("Other.sql", other),
            ("Edit.sql", &caller("SELECT 1;")),
        ]);
        let root = dir.path();
        ok(root, reader, &["impact", "Anchor"]);
        for (step, (file, body)) in steps.iter().enumerate() {
            match body {
                Some(body) if *file == "Edit.sql" => {
                    fs::write(root.join(file), caller(body)).unwrap()
                }
                Some(body) => fs::write(root.join(file), body).unwrap(),
                None => fs::remove_file(root.join(file)).unwrap(),
            }
            let kept = ok(root, reader, &["impact", "Anchor"]);
            let fresh = format!("fresh-{reader}-{step}.sqlite3");
            let (success, text) = cli(root, &fresh, reader, &["impact", "Anchor"]);
            assert!(success, "{text}");
            assert_eq!(kept, text, "{reader} step {step}");
            assert_eq!(
                state(&root.join(format!("{reader}.sqlite3"))),
                state(&root.join(fresh)),
                "{reader} step {step} {file} {body:?}"
            );
        }
    }
}

fn undefined_tables(db: &Path) -> Vec<String> {
    let connection = Connection::open(db).unwrap();
    let mut statement = connection
        .prepare("SELECT name FROM nodes WHERE kind='undefined' ORDER BY name")
        .unwrap();
    let names = statement.query_map([], |row| row.get(0)).unwrap();
    names.map(Result::unwrap).collect()
}

// A word after FROM or a write verb is not always a table. Each case names the
// tables a procedure body really uses and whether it writes something the
// legacy reader cannot follow.
#[test]
fn the_legacy_reader_makes_no_table_from_a_keyword() {
    let unread = "Cannot resolve the write target to a single table";
    let cases: &[(&str, &[&str], bool)] = &[
        // Foreign key actions write nothing.
        (
            "ALTER TABLE dbo.Lines ADD FOREIGN KEY (id) REFERENCES dbo.Parts (id)\n    ON DELETE NO ACTION ON UPDATE NO ACTION;",
            &[],
            false,
        ),
        // MERGE actions name no target of their own.
        (
            "MERGE dbo.Items AS t USING dbo.Feed AS s ON t.id = s.id\nWHEN MATCHED THEN DELETE\nWHEN NOT MATCHED THEN INSERT (id) VALUES (s.id);",
            &[],
            true,
        ),
        (
            "MERGE dbo.Items AS t USING dbo.Feed AS s ON t.id = s.id\nWHEN MATCHED THEN DELETE OUTPUT $action INTO @log;",
            &[],
            true,
        ),
        (
            "MERGE dbo.Items AS t USING dbo.Feed AS s ON t.id = s.id\nWHEN NOT MATCHED THEN INSERT (id) VALUES (s.id);",
            &[],
            true,
        ),
        // A rowset function is not a table.
        (
            "INSERT INTO OPENROWSET('SQLNCLI', 'x', 'q') SELECT 1;",
            &[],
            true,
        ),
        ("INSERT OPENQUERY(Srv, 'q') VALUES (1);", &[], true),
        ("UPDATE OPENQUERY(Srv, 'q') SET a = 1;", &[], true),
        ("DELETE OPENQUERY(Srv, 'q');", &[], true),
        (
            "DELETE FROM OPENDATASOURCE('p', 's').db.dbo.Far;",
            &[],
            true,
        ),
        // IS DISTINCT FROM compares values.
        (
            "SELECT id FROM dbo.Kept\nWHERE a IS DISTINCT FROM b AND c IS NOT DISTINCT FROM d;",
            &["dbo.Kept"],
            false,
        ),
        // A permission list names no statement.
        ("REVOKE SELECT ON dbo.Items FROM auditor;", &[], false),
        ("REVOKE DELETE FROM auditor;", &[], false),
        (
            "SELECT 1\nREVOKE CONTROL ON dbo.Items FROM auditor",
            &[],
            false,
        ),
        (
            "REVOKE GRANT OPTION FOR SELECT ON dbo.Items FROM auditor CASCADE;",
            &[],
            false,
        ),
        (
            "GRANT SELECT ON dbo.Items TO writer WITH GRANT OPTION\nDELETE FROM dbo.Kept",
            &["dbo.Kept"],
            false,
        ),
        // FOR UPDATE is a clause of a cursor, not a statement.
        (
            "DECLARE c CURSOR FOR SELECT id FROM dbo.Kept FOR UPDATE\nTHROW 50000, 'm', 1",
            &["dbo.Kept"],
            false,
        ),
        // These statements have a FROM of their own.
        ("SELECT 1\nRESTORE FILELISTONLY FROM URL = 'x'", &[], false),
        (
            "SELECT 1\nDROP SIGNATURE FROM dbo.Sign BY CERTIFICATE c",
            &[],
            false,
        ),
        // A queue is not a table.
        (
            "SELECT @n = 1\nRECEIVE TOP (1) @h = conversation_handle FROM dbo.Mail",
            &[],
            false,
        ),
        // ON also ends a SET option, so these statements still write.
        (
            "SET NOCOUNT ON\nUPDATE dbo.Kept SET a = 1\nSET XACT_ABORT ON\nDELETE FROM dbo.Gone",
            &["dbo.Gone", "dbo.Kept"],
            false,
        ),
    ];
    let mut wrong = Vec::new();
    for (body, tables, writes_unread) in cases {
        let quoted = body.replace('\'', "''");
        for (form, text) in [
            ("static", (*body).to_owned()),
            ("dynamic", format!("EXEC(N'{quoted}');")),
        ] {
            let sql = format!("CREATE PROC dbo.LookupStock AS\n{text}\n");
            let dir = project(&[("StockLookup.cs", LOOKUP), ("Procs.sql", &sql)]);
            let trace = ok(dir.path(), "legacy", &["trace", BUTTON]);
            let found = undefined_tables(&dir.path().join("legacy.sqlite3"));
            if found != *tables {
                wrong.push(format!("{form} {body:?}: tables {found:?}"));
            }
            // Dynamic text reports an unread target in its own words.
            let shown = if form == "static" {
                trace.contains(unread)
            } else {
                trace.contains("target not resolved from fixed text")
            };
            if *writes_unread && !shown || form == "static" && !*writes_unread && shown {
                wrong.push(format!("{form} {body:?}: unread write shown: {shown}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_legacy_reader_keeps_every_read_beside_a_name_it_cannot_follow() {
    let tables = "CREATE TABLE dbo.Source(id int);\nGO\nCREATE TABLE dbo.Other(id int);\n";
    let cases: &[(&str, bool)] = &[
        // A rowset target stays unresolved, and what the statement reads does not.
        (
            "UPDATE OPENQUERY(Srv, 'q') SET qty = s.qty FROM dbo.Source AS s JOIN dbo.Other AS o ON o.id = s.id;",
            true,
        ),
        (
            "DELETE OPENROWSET('p', 's', 'q') FROM dbo.Source AS s, dbo.Other AS o;",
            true,
        ),
        (
            "DELETE FROM OPENDATASOURCE('p', 's').db.dbo.Far FROM dbo.Source s JOIN dbo.Other o ON 1 = 1;",
            true,
        ),
        // Receive is not a reserved word.
        (
            "SELECT Receive FROM dbo.Source JOIN dbo.Other ON 1 = 1;",
            false,
        ),
        (
            "SELECT id FROM dbo.Source AS receive JOIN dbo.Other ON 1 = 1;",
            false,
        ),
    ];
    let mut wrong = Vec::new();
    for (body, writes_unread) in cases {
        let quoted = body.replace('\'', "''");
        for (form, text, unread) in [
            (
                "static",
                (*body).to_owned(),
                "Cannot resolve the write target to a single table",
            ),
            (
                "dynamic",
                format!("EXEC(N'{quoted}');"),
                "target not resolved from fixed text",
            ),
        ] {
            let sql = format!("CREATE PROC dbo.LookupStock AS\n{text}\n");
            let dir = project(&[
                ("StockLookup.cs", LOOKUP),
                ("Tables.sql", tables),
                ("Procs.sql", &sql),
            ]);
            let trace = ok(dir.path(), "legacy", &["trace", BUTTON]);
            for table in ["dbo.Source", "dbo.Other"] {
                let read = rows(&trace, "dbo.LookupStock", table);
                if !read.iter().any(|f| f[3].contains("SELECT")) {
                    wrong.push(format!("{form} {body:?}: no read of {table}"));
                }
            }
            if trace.contains(unread) != *writes_unread {
                wrong.push(format!("{form} {body:?}: unread write {}", !writes_unread));
            }
            let invented = undefined_tables(&dir.path().join("legacy.sqlite3"));
            if !invented.is_empty() {
                wrong.push(format!("{form} {body:?}: tables {invented:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_dbo_link_says_why_it_is_inferred_and_impact_follows_the_same_rule() {
    for reader in READERS {
        let dir = project(&[
            ("StockLookup.cs", LOOKUP),
            (
                "Tables.sql",
                "CREATE TABLE Orders(id int);\nGO\nCREATE VIEW Open_orders AS SELECT 1 AS id;\n",
            ),
            (
                "Procs.sql",
                "CREATE PROC dbo.LookupStock AS\nUPDATE dbo.Orders SET a = 1;\nSELECT id FROM dbo.Open_orders;\n",
            ),
        ]);
        let root = dir.path();
        let trace = ok(root, reader, &["trace", BUTTON]);
        let why = "definition names no schema, dbo assumed";
        link(&trace, "dbo.LookupStock", "Orders", "inferred", why);
        link(&trace, "dbo.LookupStock", "Open_orders", "inferred", why);
        for name in ["dbo.Orders", "DBO.open_orders"] {
            let impact = ok(root, reader, &["impact", name]);
            assert!(impact.contains(BUTTON), "{reader} {name}: {impact}");
        }
        let at = ok(
            root,
            reader,
            &["impact", "dbo.Orders", "--at", "Tables.sql:1"],
        );
        assert!(at.contains(BUTTON), "{reader}: {at}");
        absent(root, reader, "sales.Orders");
    }
}

#[test]
fn an_ambiguous_table_lists_a_way_to_reach_each_candidate() {
    for reader in READERS {
        let dir = project(&[
            ("StockLookup.cs", LOOKUP),
            ("Tables.sql", "CREATE TABLE Orders(id int);\n"),
            (
                "Again.sql",
                "CREATE TABLE audit.Orders(id int);\nGO\nCREATE VIEW history.Orders AS SELECT 1 AS id;\n",
            ),
            (
                "Procs.sql",
                "CREATE PROC dbo.LookupStock AS\nSELECT id FROM sales.Orders;\nSELECT id FROM Orders;\n",
            ),
        ]);
        let root = dir.path();
        let (success, text) = cli(
            root,
            &format!("{reader}.sqlite3"),
            reader,
            &["impact", "Anchor"],
        );
        assert!(!success && text.contains("table not found"), "{text}");
        ok(root, reader, &["trace", BUTTON]);
        let (success, text) = cli(
            root,
            &format!("{reader}.sqlite3"),
            reader,
            &["impact", "Orders"],
        );
        assert!(!success, "{text}");
        let listed = text
            .trim()
            .split_once("Choose one of: ")
            .unwrap_or_else(|| panic!("{reader}: {text}"))
            .1
            .split(" | excluded")
            .next()
            .unwrap();
        let mut names = Vec::new();
        for candidate in listed.split("; ") {
            let candidate = candidate.trim_end_matches(" (table without definition)");
            let mut args = vec!["impact"];
            match candidate.split_once(" --at ") {
                Some((name, site)) => args.extend([name, "--at", site]),
                None => args.push(candidate),
            }
            names.push(args[1].to_owned());
            ok(root, reader, &args);
        }
        names.sort();
        assert_eq!(
            names,
            ["Orders", "audit.Orders", "history.Orders", "sales.Orders"],
            "{reader}: {text}"
        );
    }
}
