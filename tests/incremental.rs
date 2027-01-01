use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use rusqlite::Connection;
use tempfile::{TempDir, tempdir};

const ORDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/order");

struct Sample {
    dir: TempDir,
    root: PathBuf,
}

impl Sample {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let root = dir.path().join("sources");
        fs::create_dir(&root).unwrap();
        for entry in fs::read_dir(ORDER).unwrap() {
            let entry = entry.unwrap();
            if matches!(
                entry.path().extension().and_then(|ext| ext.to_str()),
                Some("cs" | "sql")
            ) {
                fs::copy(entry.path(), root.join(entry.file_name())).unwrap();
            }
        }
        Self { dir, root }
    }

    fn db(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn query(&self, db: &Path, direction: &str, target: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_dominomap"))
            .current_dir(self.dir.path())
            .args([direction, target, "--details", "--root"])
            .arg(&self.root)
            .arg("--db")
            .arg(db)
            .output()
            .unwrap()
    }

    fn trace(&self, db: &Path) -> String {
        let output = self.query(db, "trace", "주문 저장");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
}

#[test]
fn a_legacy_graph_needs_matching_source_paths_before_its_first_upgrade() {
    let sample = Sample::new();
    let db = sample.db("legacy.sqlite3");
    let expected = sample.trace(&db);
    // Recreate the original two-table layout in this disposable database.
    Connection::open(&db)
        .unwrap()
        .execute_batch(
            "DROP TABLE files;
         DROP TABLE contents;
         DROP TABLE source_root;
         ALTER TABLE edges DROP COLUMN flow;
         PRAGMA user_version = 0;",
        )
        .unwrap();

    let other = sample.dir.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("Other.sql"), "CREATE TABLE dbo.Other (Id INT);").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_dominomap"))
        .current_dir(&other)
        .args(["impact", "Other", "--db"])
        .arg(&db)
        .output()
        .unwrap();
    assert!(!result.status.success());
    let version = || {
        Connection::open(&db)
            .unwrap()
            .pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))
            .unwrap()
    };
    assert_eq!(version(), 0);
    assert_eq!(sample.trace(&db), expected);
    assert_eq!(version(), 1);
}

#[test]
fn reuse_preserves_unrelated_rows_and_tracks_edits_and_removals() {
    let sample = Sample::new();
    let db = sample.db("incremental.sqlite3");
    let initial = sample.trace(&db);
    assert!(initial.contains("dbo.SaveOrder\tdbo.Orders"));

    // Make rewriting unaffected records fail even if their values would be identical.
    Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER keep_unchanged_source BEFORE DELETE ON files
                WHEN old.path = 'Orders.sql'
                BEGIN SELECT RAISE(ABORT, 'unchanged source deleted'); END;
             CREATE TRIGGER keep_unchanged_table BEFORE DELETE ON nodes
                WHEN old.kind = 'table' AND old.name = 'dbo.Orders'
                BEGIN SELECT RAISE(ABORT, 'unchanged node deleted'); END;",
        )
        .unwrap();

    let service = sample.root.join("OrderService.cs");
    let original = fs::read_to_string(&service).unwrap();
    let edited = original.replace("adapter.Update(rows)", "adapter.Absent(rows)");
    assert_ne!(original, edited);
    assert_eq!(original.len(), edited.len());
    let original_time = service.metadata().unwrap().modified().unwrap();
    fs::write(&service, edited).unwrap();
    fs::File::options()
        .write(true)
        .open(&service)
        .unwrap()
        .set_modified(original_time)
        .unwrap();
    assert_eq!(
        service.metadata().unwrap().modified().unwrap(),
        original_time
    );
    let trace = sample.trace(&db);
    assert!(!trace.contains("dbo.SaveOrder\tdbo.Orders"));
    assert_eq!(trace, sample.trace(&sample.db("fresh-edited.sqlite3")));

    fs::remove_file(&service).unwrap();
    let trace = sample.trace(&db);
    assert!(trace.contains("WCF server implementation"));
    assert_eq!(trace, sample.trace(&sample.db("fresh-removed.sqlite3")));
    let connection = Connection::open(&db).unwrap();
    assert_eq!(
        connection
            .query_row(
                "SELECT count(*) FROM files WHERE path='OrderService.cs'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    drop(connection);

    fs::write(&service, original).unwrap();
    assert_eq!(sample.trace(&db), initial);
}

#[test]
fn deleting_the_search_target_commits_but_parse_failure_rolls_back() {
    let sample = Sample::new();
    let db = sample.db("incremental.sqlite3");
    let initial = sample.trace(&db);
    let service = sample.root.join("OrderService.cs");
    let original = fs::read_to_string(&service).unwrap();

    fs::write(&service, "namespace Shop { public class").unwrap();
    let malformed = sample.query(&db, "trace", "주문 저장");
    assert!(!malformed.status.success());
    assert!(String::from_utf8_lossy(&malformed.stderr).contains("OrderService.cs"));
    let connection = Connection::open(&db).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM edges", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        8
    );
    drop(connection);
    fs::write(&service, original).unwrap();
    assert_eq!(sample.trace(&db), initial);

    // SQL still names the table after its definition goes.
    fs::remove_file(sample.root.join("Orders.sql")).unwrap();
    let undefined = sample.query(&db, "impact", "Orders");
    assert!(undefined.status.success());
    assert!(String::from_utf8_lossy(&undefined.stdout).contains("table definition not found"));
    // The last reference takes the target with it.
    fs::remove_file(sample.root.join("SaveOrder.sql")).unwrap();
    let missing = sample.query(&db, "impact", "Orders");
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("not found"));
    let connection = Connection::open(&db).unwrap();
    assert_eq!(
        connection
            .query_row(
                "SELECT count(*) FROM nodes
                 WHERE kind IN ('table','undefined') AND name='dbo.Orders'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    let incremental = sample.trace(&db);
    assert_eq!(incremental, sample.trace(&sample.db("fresh.sqlite3")));
}

#[test]
fn moving_a_partial_service_method_relinks_the_contract_in_another_file() {
    let sample = Sample::new();
    let db = sample.db("partial.sqlite3");
    let file = sample.root.join("OrderService.cs");
    let text = fs::read_to_string(&file).unwrap().replace(
        "class OrderService : IOrderService",
        "partial class OrderService",
    );
    fs::write(
        sample.root.join("Binding.cs"),
        "namespace Shop { public partial class OrderService : IOrderService {} }",
    )
    .unwrap();
    fs::write(&file, &text).unwrap();
    assert!(sample.trace(&db).contains("dbo.SaveOrder\tdbo.Orders"));
    fs::write(&file, format!("\n{text}")).unwrap();
    assert_eq!(sample.trace(&db), sample.trace(&sample.db("fresh.sqlite3")));
}

#[test]
fn reads_a_generated_adapter_larger_than_four_mib() {
    let sample = Sample::new();
    let adapter = sample.root.join("OrdersTableAdapter.Designer.cs");
    let original = fs::read_to_string(&adapter).unwrap();
    let mut generated = String::from("public interface GeneratedInventory {\n");
    let mut n = 0;
    while generated.len() <= 4 * 1024 * 1024 {
        generated.push_str(&format!(
            "    System.Data.DataTable GetWarehouseStockBatch{n}(int locationId, string itemCode, System.DateTime minimumTimestamp, bool includeReserved, int quantityLimit);\n"
        ));
        n += 1;
    }
    generated.push_str("}\n");
    let large = original.replacen("namespace Shop", &(generated + "namespace Shop"), 1);
    assert!(large.find("this._adapter.Update(rows)").unwrap() > 4 * 1024 * 1024);
    fs::write(&adapter, large).unwrap();

    let db = sample.db("large.sqlite3");
    let trace = sample.trace(&db);
    assert!(
        trace.contains("Shop.OrdersTableAdapter.Update\tShop.OrdersTableAdapter.InsertCommand")
    );
    assert!(trace.contains("dbo.SaveOrder\tdbo.Orders"));
    let row = trace
        .lines()
        .find(|row| row.contains("\tShop.OrdersTableAdapter.InsertCommand\t"))
        .unwrap();
    let line: usize = row.rsplit('\t').next().unwrap().parse().unwrap();
    assert!(line > n);
    assert!(
        fs::read_to_string(&adapter)
            .unwrap()
            .lines()
            .nth(line - 1)
            .unwrap()
            .contains("this._adapter.Update(rows)")
    );
    let impact = sample.query(&db, "impact", "Orders");
    assert!(impact.status.success());
    assert!(
        String::from_utf8_lossy(&impact.stdout).contains("Shop.OrderForm.Save_Click\t주문 저장")
    );
}

#[test]
fn a_same_size_edit_in_a_file_too_large_to_keep_is_parsed_again() {
    let sample = Sample::new();
    let db = sample.db("incremental.sqlite3");
    let file = sample.root.join("Large.sql");
    // A helper keeps at most KEEP bytes of one file (src/index/read.rs, 128 KiB
    // now). This file must stay far above it, so the edit takes the path that keeps
    // only the key and reads again. Raise this size together with KEEP.
    let padding = format!("/*\n{}*/\n", "synthetic padding line\n".repeat(50_000));
    assert!(padding.len() >= 1024 * 1024);
    let original = format!(
        "{padding}CREATE TABLE dbo.LargeA (Id INT);\nCREATE TABLE dbo.LargeB (Id INT);\nGO\n\
         CREATE PROCEDURE dbo.ReadLarge AS\nSELECT Id FROM dbo.LargeA;\n"
    );
    fs::write(&file, &original).unwrap();
    let output = |db: &Path, direction: &str, target: &str| {
        let result = sample.query(db, direction, target);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    };
    assert!(output(&db, "impact", "LargeA").contains("dbo.ReadLarge"));

    let time = file.metadata().unwrap().modified().unwrap();
    let edited = original.replace("FROM dbo.LargeA", "FROM dbo.LargeB");
    assert_eq!(original.len(), edited.len());
    fs::write(&file, edited).unwrap();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(time)
        .unwrap();

    let changed = output(&db, "impact", "LargeB");
    assert!(changed.contains("dbo.ReadLarge"));
    let fresh = sample.db("fresh.sqlite3");
    assert_eq!(changed, output(&fresh, "impact", "LargeB"));
    assert_eq!(
        output(&db, "find", "ReadLarge"),
        output(&fresh, "find", "ReadLarge")
    );
}
