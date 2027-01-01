use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    process::{Command, Output},
};

use rusqlite::Connection;
use tempfile::tempdir;

const ORDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/order");

fn fixture(root: &Path) {
    for entry in fs::read_dir(ORDER).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), root.join(entry.file_name())).unwrap();
    }
    fs::write(
        root.join("SaveOrder.sql"),
        "CREATE PROCEDURE dbo.SaveOrder @Quantity INT
AS
BEGIN
    UPDATE TOP (1) dbo.Orders SET Quantity = @Quantity;
END;
",
    )
    .unwrap();
}

fn run(root: &Path, db: &str, direction: &str, term: &str, parser: Option<&str>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_dominomap"));
    cmd.current_dir(root)
        .args([direction, term, "--db", db, "--details"]);
    if let Some(parser) = parser {
        cmd.args(["--sql-parser", parser]);
    }
    cmd.output().unwrap()
}

fn answer(root: &Path, db: &str, direction: &str, term: &str, parser: Option<&str>) -> String {
    let output = run(root, db, direction, term, parser);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn hashes(db: &Path) -> BTreeMap<String, Vec<u8>> {
    let connection = Connection::open(db).unwrap();
    connection
        .prepare("SELECT path, hash FROM files")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn switching_parsers_refreshes_only_sql_and_matches_a_fresh_index() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    let db = "switch.sqlite3";
    let fresh = "fresh.sqlite3";
    let legacy = answer(root, db, "trace", "주문 저장", Some("legacy"));
    assert!(!legacy.contains("dbo.SaveOrder\tdbo.Orders"), "{legacy}");
    let initial = hashes(&root.join(db));

    let find = answer(root, db, "find", "Orders", None);
    assert!(find.contains("dbo.Orders\ttable\texact"), "{find}");
    assert_eq!(
        find,
        answer(root, fresh, "find", "Orders", Some("tree-sitter"))
    );
    let switched = hashes(&root.join(db));
    assert_eq!(switched, hashes(&root.join(fresh)));
    assert_eq!(switched.len(), initial.len());
    for (path, hash) in &initial {
        assert_eq!(&switched[path] != hash, path.ends_with(".sql"), "{path}");
    }

    let trace = answer(root, db, "trace", "주문 저장", None);
    assert!(
        trace.contains("dbo.SaveOrder\tdbo.Orders\tconfirmed\tStatic UPDATE of table"),
        "{trace}"
    );
    let impact = answer(root, db, "impact", "Orders", None);
    assert!(impact.contains("Shop.OrderForm.Save_Click\t주문 저장"));
    for (direction, term, actual) in [("trace", "주문 저장", trace), ("impact", "Orders", impact)]
    {
        assert_eq!(
            actual,
            answer(root, fresh, direction, term, Some("tree-sitter"))
        );
    }
    assert_eq!(
        answer(root, db, "trace", "주문 저장", Some("legacy")),
        legacy
    );
    assert_eq!(hashes(&root.join(db)), initial);
}

#[test]
fn recovered_statements_and_edited_dependencies_match_new_indexes() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    let path = root.join("SaveOrder.sql");
    let side = root.join("Stock.sql");
    fs::write(&side, "CREATE TABLE sales.Stock (id INT);").unwrap();
    let text = "-- 주문 출고\nCREATE PROC dbo.SaveOrder AS BEGIN
UPDATE TOP (1) dbo.Orders SET Quantity=1;
UPDATE dbo.Damaged SET qty= WHERE id=3;
SELECT * FROM sales.Stock;
END;";
    fs::write(&path, text).unwrap();
    let reader = None;
    let compare = |db: &str| {
        let current = answer(root, "incremental.sqlite3", "trace", "주문 저장", reader);
        assert_eq!(current, answer(root, db, "trace", "주문 저장", reader));
        current
    };
    let trace = compare("new1.sqlite3");
    assert!(trace.contains("dbo.SaveOrder\tdbo.Orders\tconfirmed"));
    assert!(trace.contains("dbo.SaveOrder\tsales.Stock\tconfirmed"));
    assert!(
        trace
            .lines()
            .any(|row| row.contains("unresolved\tSQL syntax error")
                && row.ends_with("\tSaveOrder.sql\t4")),
        "{trace}"
    );
    assert!(!trace.contains("dbo.Damaged"));
    let header = answer(root, "incremental.sqlite3", "find", "주문출고", reader);
    assert!(header.contains("주문 출고\tprocedure header\ttext only"));

    fs::write(
        &path,
        text.replace(
            "UPDATE dbo.Damaged SET qty= WHERE id=3;",
            "EXEC(N'DELETE TOP (1) FROM sales.Stock');",
        ),
    )
    .unwrap();
    let changed = compare("new2.sqlite3");
    assert!(changed.contains("dbo.SaveOrder\tsales.Stock\tinferred\tDynamic SQL DELETE"));
    assert!(changed.contains("unresolved 0"));
    assert_eq!(
        answer(root, "incremental.sqlite3", "impact", "Stock", reader),
        answer(root, "new2.sqlite3", "impact", "Stock", reader)
    );
    fs::remove_file(side).unwrap();
    let removed = compare("new3.sqlite3");
    assert!(removed.lines().any(|row| {
        row.starts_with("dbo.SaveOrder\tsales.Stock\tinferred\t")
            && row.contains("table definition not found")
    }));
    assert!(!removed.contains("dbo.SaveOrder\tsales.Stock\tconfirmed"));
}

#[test]
fn failed_parser_switch_preserves_the_previous_index() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    let db = "switch.sqlite3";
    let initial = answer(root, db, "trace", "주문 저장", Some("legacy"));
    let db_path = root.join(db);
    let before = hashes(&db_path);
    Connection::open(&db_path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse_final_sql_update BEFORE UPDATE OF hash ON files
             WHEN old.path = 'SaveOrder.sql'
             BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END;",
        )
        .unwrap();
    let failed = run(root, db, "trace", "주문 저장", None);
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("synthetic failure"));
    assert_eq!(hashes(&db_path), before);
    assert_eq!(
        answer(root, db, "trace", "주문 저장", Some("legacy")),
        initial
    );
}
