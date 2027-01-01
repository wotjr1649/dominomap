use std::fs;
use std::path::Path;
use std::process::Command;

use tempfile::tempdir;

const CHANGES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/changes");

struct Edge<'a> {
    from: &'a str,
    to: &'a str,
    confidence: &'a str,
    reason: &'a str,
}

fn query(work: &Path, root: &Path, direction: &str, term: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_dominomap"))
        .current_dir(work)
        .args([direction, term, "--root"])
        .arg(root)
        .args(["--db", "changes.sqlite3", "--details"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn edges(report: &str) -> Vec<Edge<'_>> {
    let (_, tsv) = report
        .split_once("from\tto\tconfidence\treason\tfile\tline\n")
        .unwrap();
    tsv.lines()
        .map(|line| {
            let fields: Vec<_> = line.split('\t').collect();
            assert_eq!(fields.len(), 6, "{line}");
            Edge {
                from: fields[0],
                to: fields[1],
                confidence: fields[2],
                reason: fields[3],
            }
        })
        .collect()
}

fn edge<'a, 'b>(edges: &'b [Edge<'a>], from: &str, to: &str) -> &'b Edge<'a> {
    edges
        .iter()
        .find(|link| link.from == from && link.to == to)
        .unwrap_or_else(|| panic!("Missing edge {from} -> {to}"))
}

const WRITES: [(&str, &str, &str, &str); 3] = [
    ("InsertCommand", "Added", "dbo.AddStock", "INSERT"),
    ("UpdateCommand", "Modified", "dbo.ChangeStock", "UPDATE"),
    ("DeleteCommand", "Deleted", "dbo.RemoveStock", "DELETE"),
];

fn check_write(
    links: &[Edge<'_>],
    (command, state, procedure, operation): (&str, &str, &str, &str),
    confidence: &str,
) {
    let command = format!("Warehouse.StockAdapter.{command}");
    let dispatch = edge(links, "Warehouse.StockAdapter.Update", &command);
    assert_eq!(dispatch.confidence, confidence);
    assert!(dispatch.reason.contains(&format!("DataRowState.{state}")));
    edge(links, &command, procedure);
    let access = edge(links, procedure, "dbo.Stock");
    assert!(access.reason.contains(operation));
}

#[test]
fn follows_both_reads_and_limits_reverse_impact_to_their_callers() {
    let dir = tempdir().unwrap();
    let root = Path::new(CHANGES);
    let report = query(dir.path(), root, "trace", "재고 조회");
    let links = edges(&report);
    for (adapter, proc, table) in [
        ("StockAdapter", "dbo.ListStock", "dbo.Stock"),
        ("LocationAdapter", "dbo.ListLocations", "dbo.Locations"),
    ] {
        let fill = format!("Warehouse.{adapter}.FillBy");
        let select = format!("Warehouse.{adapter}.SelectCommand");
        edge(&links, "Warehouse.StockForm.Query_Click", &fill);
        edge(&links, &fill, &select);
        edge(&links, &select, proc);
        assert!(edge(&links, proc, table).reason.contains("SELECT"));
    }
    let report = query(dir.path(), root, "impact", "dbo.Locations");
    let reverse = edges(&report);
    edge(&reverse, "dbo.Locations", "dbo.ListLocations");
    edge(&reverse, "Warehouse.StockForm.Query_Click", "재고 조회");
    assert!(
        !reverse
            .iter()
            .any(|link| { matches!(link.to, "재고 저장" | "재고 수정" | "dbo.ListStock") })
    );

    let report = query(dir.path(), root, "impact", "dbo.Stock");
    let reverse = edges(&report);
    for (handler, button) in [
        ("Warehouse.StockForm.Query_Click", "재고 조회"),
        ("Warehouse.StockForm.Save_Click", "재고 저장"),
        ("Warehouse.StockForm.Change_Click", "재고 수정"),
    ] {
        edge(&reverse, handler, button);
    }
    assert!(!reverse.iter().any(|link| link.to == "dbo.ListLocations"));
}

#[test]
fn unknown_row_state_lists_each_conditional_write() {
    let dir = tempdir().unwrap();
    let report = query(dir.path(), Path::new(CHANGES), "trace", "재고 저장");
    let links = edges(&report);
    for write in WRITES {
        check_write(&links, write, "inferred");
    }
    assert!(!links.iter().any(|link| link.to.ends_with(".SelectCommand")));
}

fn copy_sources(root: &Path) {
    fs::create_dir(root).unwrap();
    for entry in fs::read_dir(CHANGES).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), root.join(entry.file_name())).unwrap();
    }
}

#[test]
fn deleting_one_of_two_adapters_keeps_the_other_path_and_explains_the_gap() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("source");
    copy_sources(&root);
    assert!(query(dir.path(), &root, "trace", "재고 조회").contains("dbo.Locations"));
    fs::remove_file(root.join("LocationAdapter.Designer.cs")).unwrap();
    let report = query(dir.path(), &root, "trace", "재고 조회");
    let links = edges(&report);
    edge(&links, "dbo.ListStock", "dbo.Stock");
    assert!(!report.contains("dbo.Locations"));
    assert!(
        links
            .iter()
            .any(|e| e.confidence == "unresolved" && e.reason.contains("LocationAdapter.FillBy")),
        "{report}"
    );
}

#[test]
fn reverse_impact_excludes_a_caller_with_a_different_row_state() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("source");
    copy_sources(&root);
    let sql = root.join("Warehouse.sql");
    let original = fs::read_to_string(&sql).unwrap();
    let insert = original.replace("INSERT INTO dbo.Stock", "INSERT INTO dbo.Incoming");
    fs::write(
        sql,
        format!("CREATE TABLE dbo.Incoming (StockId INT, Quantity INT);\nGO\n{insert}"),
    )
    .unwrap();
    let report = query(dir.path(), &root, "impact", "Incoming");
    let links = edges(&report);
    edge(&links, "Warehouse.StockForm.Save_Click", "재고 저장");
    assert_eq!(
        edge(
            &links,
            "Warehouse.StockAdapter.InsertCommand",
            "Warehouse.StockAdapter.Update"
        )
        .confidence,
        "inferred"
    );
    assert!(
        !report.contains("재고 수정") && !report.contains("Change_Click"),
        "{report}"
    );
}

#[test]
fn each_explicit_row_state_selects_only_its_own_command() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("source");
    copy_sources(&root);
    let form = root.join("StockForm.cs");
    let original = fs::read_to_string(&form).unwrap();
    assert!(original.contains("DataRowState.Modified"));
    for write in WRITES {
        let (_, state, _, _) = write;
        fs::write(
            &form,
            original.replace("DataRowState.Modified", &format!("DataRowState.{state}")),
        )
        .unwrap();
        let report = query(dir.path(), &root, "trace", "재고 수정");
        let links = edges(&report);
        check_write(&links, write, "confirmed");
        let commands: Vec<_> = links
            .iter()
            .filter(|link| link.from == "Warehouse.StockAdapter.Update")
            .map(|link| link.to)
            .collect();
        assert_eq!(commands, [format!("Warehouse.StockAdapter.{}", write.0)]);
    }
}

#[test]
fn a_known_write_does_not_hide_a_different_ambiguous_command_or_lose_its_evidence() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("source");
    fs::create_dir(&root).unwrap();
    for entry in fs::read_dir(CHANGES).unwrap() {
        let path = entry.unwrap().path();
        let text=fs::read_to_string(&path).unwrap()
            .replace("stockAdapter.Update(rows);",
             "stockAdapter.Update(rows);\n stockAdapter.Update(rows.GetChanges(DataRowState.Added));")
            .replace("this._adapter.UpdateCommand.CommandText =",
             "this._adapter.UpdateCommand.CommandText = choice;\n this._adapter.UpdateCommand.CommandText =");
        fs::write(root.join(path.file_name().unwrap()), text).unwrap();
    }
    let answer = query(dir.path(), &root, "trace", "재고 저장");
    let links = edges(&answer);
    assert!(
        links
            .iter()
            .any(|l| l.to.ends_with(".InsertCommand") && l.confidence == "confirmed"),
        "{answer}"
    );
    assert!(
        links
            .iter()
            .any(|l| l.confidence == "unresolved" && l.reason.contains("UpdateCommand")),
        "{answer}"
    );
    assert!(!answer.contains("dbo.ChangeStock"));
    assert!(answer.contains("dbo.RemoveStock"));
}
