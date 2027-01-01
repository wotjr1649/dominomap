use std::{fs, path::Path, process::Command};

use tempfile::tempdir;

const BUTTON: &str = "창고 재고 확인";
const LOOKUP: &str = include_str!("fixtures/dynamic/StockLookup.cs");
const SQL: &str = include_str!("fixtures/dynamic/Warehouse.sql");

fn run(root: &Path, direction: &str, target: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_dominomap"))
        .current_dir(root)
        .args([direction, target, "--details"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn edge<'a>(report: &'a str, from: &str, to: &str, confidence: &str) -> Vec<&'a str> {
    report
        .lines()
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .find(|fields| fields.len() == 6 && fields[..3] == [from, to, confidence])
        .unwrap_or_else(|| panic!("Missing {from} -> {to} ({confidence}) in:\n{report}"))
}

#[test]
fn traces_static_dynamic_and_unresolved_sql_and_refreshes_the_index() {
    let fixture = tempdir().unwrap();
    let root = fixture.path();
    let sql_path = root.join("Warehouse.sql");
    fs::write(&sql_path, SQL).unwrap();
    fs::write(root.join("StockLookup.cs"), LOOKUP).unwrap();

    let trace = run(root, "trace", BUTTON);
    edge(&trace, "dbo.LookupStock", "dbo.StockCatalog", "confirmed");
    let restored = edge(&trace, "dbo.LookupStock", "dbo.StockLive", "inferred");
    let reason = restored[3].to_ascii_lowercase();
    assert!(reason.contains("dynamic") && reason.contains("select"));
    let exec_line = SQL
        .lines()
        .position(|line| line.contains("EXEC sys.sp_executesql"))
        .unwrap()
        + 1;
    assert_eq!(&restored[4..], ["Warehouse.sql", &exec_line.to_string()]);
    let gap = edge(&trace, "dbo.LookupStock", "?", "unresolved");
    assert_eq!(&gap[4..], &restored[4..]);
    assert!(!trace.contains("dbo.UnusedStock"));

    let reverse = run(root, "impact", "dbo.StockLive");
    let changed_edge = edge(&reverse, "dbo.StockLive", "dbo.LookupStock", "inferred");
    assert_eq!(&changed_edge[3..], &restored[3..]);
    assert!(reverse.contains(BUTTON));

    let updated_sql = SQL.replace("N'StockLive'", "N'StockArchive'");
    fs::write(sql_path, updated_sql).unwrap();
    let updated = run(root, "trace", BUTTON);
    edge(&updated, "dbo.LookupStock", "dbo.StockArchive", "inferred");
    assert!(!updated.contains("dbo.StockLive"));
    assert!(!run(root, "impact", "dbo.StockLive").contains(BUTTON));
    assert!(run(root, "impact", "dbo.StockArchive").contains(BUTTON));
}

#[test]
fn short_names_relink_when_a_second_schema_appears() {
    let fixture = tempdir().unwrap();
    let root = fixture.path();
    fs::write(root.join("StockLookup.cs"), LOOKUP).unwrap();
    fs::write(
        root.join("Caller.sql"),
        "CREATE PROC dbo.LookupStock AS EXEC Refresh;",
    )
    .unwrap();
    fs::write(root.join("East.sql"),"CREATE TABLE dbo.Bins(id int);\nGO\nCREATE PROC east.Refresh AS EXEC (N'SELECT * FROM Bins');").unwrap();
    let first = run(root, "trace", BUTTON);
    edge(&first, "dbo.LookupStock", "east.Refresh", "confirmed");
    edge(&first, "east.Refresh", "dbo.Bins", "inferred");
    fs::write(
        root.join("West.sql"),
        "CREATE PROC west.Refresh AS SELECT id FROM dbo.Bins;",
    )
    .unwrap();
    let next = run(root, "trace", BUTTON);
    edge(&next, "dbo.LookupStock", "east.Refresh", "inferred");
    edge(&next, "dbo.LookupStock", "west.Refresh", "inferred");
    assert!(!next.contains("dbo.LookupStock\teast.Refresh\tconfirmed"));
    fs::remove_file(root.join("West.sql")).unwrap();
    assert_eq!(run(root, "trace", BUTTON), first);
}

fn compare_fresh(root: &Path) -> String {
    let actual = run(root, "trace", BUTTON);
    let fresh = tempdir().unwrap();
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        if matches!(
            entry.path().extension().and_then(|e| e.to_str()),
            Some("sql" | "cs")
        ) {
            fs::copy(entry.path(), fresh.path().join(entry.file_name())).unwrap();
        }
    }
    assert_eq!(actual, run(fresh.path(), "trace", BUTTON));
    actual
}

#[test]
fn tied_procedures_keep_fresh_order_after_a_late_addition_and_body_edit() {
    let fixture = tempdir().unwrap();
    let root = fixture.path();
    let caller = root.join("Caller.sql");
    fs::write(root.join("StockLookup.cs"), LOOKUP).unwrap();
    fs::write(&caller, "CREATE PROC dbo.LookupStock AS SELECT 1;").unwrap();
    fs::write(
        root.join("Z.sql"),
        "CREATE PROC dbo.CheckQty AS SELECT id FROM dbo.Zed;",
    )
    .unwrap();
    run(root, "trace", BUTTON);
    fs::write(
        root.join("A.sql"),
        "CREATE PROC dbo.CheckQty AS SELECT id FROM dbo.Alpha;",
    )
    .unwrap();
    run(root, "trace", BUTTON);
    fs::write(&caller, "CREATE PROC dbo.LookupStock AS EXEC dbo.CheckQty;").unwrap();
    let actual = compare_fresh(root);
    assert!(actual.contains("dbo.Alpha") && actual.contains("dbo.Zed"));
}

#[test]
fn sql_edits_and_deletions_match_fresh_builds_for_shared_and_missing_targets() {
    let fixture = tempdir().unwrap();
    let root = fixture.path();
    let caller = root.join("Caller.sql");
    let left = root.join("Left.sql");
    let right = root.join("Right.sql");
    let body = "CREATE PROC dbo.LookupStock AS SELECT id FROM dbo.Bins;";
    let table = "CREATE TABLE dbo.Bins(id int);";
    fs::write(root.join("StockLookup.cs"), LOOKUP).unwrap();
    fs::write(&caller, body).unwrap();
    fs::write(&left, table).unwrap();
    fs::write(&right, table).unwrap();
    let compare = || compare_fresh(root);

    edge(&compare(), "dbo.LookupStock", "dbo.Bins", "inferred");
    fs::remove_file(&left).unwrap();
    edge(&compare(), "dbo.LookupStock", "dbo.Bins", "confirmed");

    // Keep byte length, timestamp and declaration identity unchanged.
    let modified = caller.metadata().unwrap().modified().unwrap();
    fs::write(&caller, body.replace("Bins", "Lots")).unwrap();
    fs::File::options()
        .write(true)
        .open(&caller)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let missing = compare();
    let link = edge(&missing, "dbo.LookupStock", "dbo.Lots", "inferred");
    assert!(link[3].contains("table definition not found"), "{missing}");
    // An added name in an existing file must wake up an unresolved caller.
    fs::write(&right, table.replace("Bins", "Lots")).unwrap();
    edge(&compare(), "dbo.LookupStock", "dbo.Lots", "confirmed");
    fs::remove_file(&caller).unwrap();
    assert!(compare().contains("Missing procedure dbo.LookupStock"));
}

#[test]
fn follows_procedure_calls_and_removes_links_when_definitions_disappear() {
    let fixture = tempdir().unwrap();
    let root = fixture.path();
    fs::write(root.join("StockLookup.cs"), LOOKUP).unwrap();
    fs::write(
        root.join("Caller.sql"),
        "CREATE TABLE dbo.CurrentStock (id int);
CREATE TABLE dbo.RestoredStock (id int);
GO
CREATE PROCEDURE dbo.LookupStock AS
BEGIN
    EXEC dbo.Refresh;
    EXEC(N'EXEC dbo.Restore');
END;",
    )
    .unwrap();
    let callees = root.join("Procedures.sql");
    fs::write(
        &callees,
        "CREATE PROCEDURE dbo.Refresh AS SELECT id FROM dbo.CurrentStock;
GO
CREATE PROCEDURE dbo.Restore AS SELECT id FROM dbo.RestoredStock;",
    )
    .unwrap();

    let trace = run(root, "trace", BUTTON);
    for (procedure, table, confidence) in [
        ("dbo.Refresh", "dbo.CurrentStock", "confirmed"),
        ("dbo.Restore", "dbo.RestoredStock", "inferred"),
    ] {
        let call = edge(&trace, "dbo.LookupStock", procedure, confidence);
        edge(&trace, procedure, table, "confirmed");
        let impact = run(root, "impact", table);
        let reverse = edge(&impact, procedure, "dbo.LookupStock", confidence);
        assert_eq!(&reverse[3..], &call[3..]);
        assert!(impact.contains(BUTTON));
    }

    fs::remove_file(callees).unwrap();
    let updated = run(root, "trace", BUTTON);
    let gaps: Vec<_> = updated
        .lines()
        .filter(|line| line.starts_with("dbo.LookupStock\t?\tunresolved\t"))
        .collect();
    assert_eq!(gaps.len(), 2, "{updated}");
    assert!(gaps.iter().any(|line| line.ends_with("\tCaller.sql\t6")));
    assert!(gaps.iter().any(|line| line.ends_with("\tCaller.sql\t7")));
    assert!(!updated.contains("dbo.CurrentStock"));
    assert!(!updated.contains("dbo.RestoredStock"));
    assert!(!run(root, "impact", "dbo.CurrentStock").contains(BUTTON));
    assert!(!run(root, "impact", "dbo.RestoredStock").contains(BUTTON));
}
