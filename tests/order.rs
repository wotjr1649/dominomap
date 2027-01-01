use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use rusqlite::Connection;
use tempfile::tempdir;

const ORDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/order");

fn cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dominomap"))
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap()
}

fn success(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn steps(report: &str) -> Vec<Vec<&str>> {
    let (_, tsv) = report
        .split_once("from\tto\tconfidence\treason\tfile\tline\n")
        .unwrap();
    tsv.lines().map(|line| line.split('\t').collect()).collect()
}

#[test]
fn walks_the_same_stored_evidence_in_reverse() {
    let dir = tempdir().unwrap();
    let forward = success(cli(
        dir.path(),
        &["trace", "주문 저장", "--root", ORDER, "--details"],
    ));
    let back = success(cli(
        dir.path(),
        &["impact", "orders", "--root", ORDER, "--details"],
    ));
    let nodes = [
        "주문 저장",
        "Shop.OrderForm.Save_Click",
        "Shop.OrderClient.SaveOrder",
        "Shop.IOrderService.SaveOrder",
        "Shop.OrderService.SaveOrder",
        "Shop.OrdersTableAdapter.Update",
        "Shop.OrdersTableAdapter.InsertCommand",
        "dbo.SaveOrder",
        "dbo.Orders",
    ];
    let trace = steps(&forward);
    let impact = steps(&back);
    assert_eq!(trace.len(), nodes.len() - 1);
    assert_eq!(impact.len(), trace.len());
    for (i, (edge, reverse)) in trace.iter().zip(impact.iter().rev()).enumerate() {
        assert_eq!(edge.len(), 6);
        assert_eq!(&edge[..2], &nodes[i..i + 2]);
        assert_eq!([reverse[0], reverse[1]], [edge[1], edge[0]]);
        assert_eq!(&edge[2..], &reverse[2..]);
        assert_eq!(edge[2], "confirmed");
        assert!(!edge[3].is_empty());
        let file = fs::read_to_string(Path::new(ORDER).join(edge[4])).unwrap();
        assert!(
            file.lines()
                .nth(edge[5].parse::<usize>().unwrap() - 1)
                .is_some_and(|s| !s.trim().is_empty())
        );
    }
    assert!(trace[1][3].contains("rows.Rows.Add at line 21"));
    assert!(trace[5][3].contains("DataRowState.Added"));
    assert!(trace[7][3].contains("INSERT"));
    let db = Connection::open(dir.path().join("dominomap.sqlite3")).unwrap();
    let count: i64 = db
        .query_row("SELECT count(*) FROM edges", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 8);
}

fn sample(root: &Path, rewrite: impl Fn(&str, &str) -> String) {
    for file in fs::read_dir(ORDER).unwrap() {
        let file = file.unwrap();
        let path = file.path();
        if !matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("cs" | "sql")
        ) {
            continue;
        }
        let source = fs::read_to_string(&path).unwrap();
        let name = file.file_name();
        let changed = rewrite(name.to_str().unwrap(), &source);
        if !changed.is_empty() {
            fs::write(root.join(name), changed).unwrap();
        }
    }
}

#[test]
fn reports_a_missing_server_without_crossing_the_gap() {
    let dir = tempdir().unwrap();
    sample(dir.path(), |name, text| {
        if name == "OrderService.cs" {
            String::new()
        } else {
            text.into()
        }
    });
    fs::write(
        dir.path().join("Other.cs"),
        "namespace Shop { class Other { public void SaveOrder(DataTable rows) {} } }",
    )
    .unwrap();
    let trace = success(cli(dir.path(), &["trace", "주문 저장", "--details"]));
    let edges = steps(&trace);
    assert_eq!(
        &edges.last().unwrap()[..3],
        &["Shop.IOrderService.SaveOrder", "?", "unresolved"]
    );
    assert!(trace.contains("unresolved 1"));
    assert!(trace.contains("WCF server implementation"));
    assert!(!trace.contains("dbo.Orders"));
    let impact = success(cli(dir.path(), &["impact", "dbo.Orders"]));
    assert!(impact.contains("Shop.OrdersTableAdapter.Update -> ?"));
    assert!(!impact.contains("주문 저장"));
}

#[test]
fn follows_renamed_symbols_and_honours_custom_paths() {
    let dir = tempdir().unwrap();
    let src = dir.path().join("nested");
    fs::create_dir(&src).unwrap();
    sample(&src, |_, text| {
        text.replace("주문 저장", "발송 등록")
            .replace("SaveOrder", "Dispatch")
            .replace("Orders", "Parcels")
            .replace("Shop", "Shipping")
            .replace("Save_Click", "Dispatch_Click")
    });
    fs::rename(src.join("OrderService.cs"), src.join("Server.cs")).unwrap();
    let args = [
        "trace",
        "발송 등록",
        "--db",
        "map.db",
        "--root",
        "nested",
        "--details",
    ];
    let report = success(cli(dir.path(), &args));
    assert!(report.contains("Shipping.OrderForm.Dispatch_Click"));
    assert!(report.contains("Server.cs"));
    assert_eq!(
        &steps(&report).last().unwrap()[..2],
        &["dbo.Dispatch", "dbo.Parcels"]
    );
    assert!(dir.path().join("map.db").exists());
    assert!(!dir.path().join("dominomap.sqlite3").exists());
    assert!(!src.join("dominomap.sqlite3").exists());
    assert!(!src.join("map.db").exists());
}

#[test]
fn a_procedure_name_or_a_comment_does_not_prove_a_write() {
    let dir = tempdir().unwrap();
    sample(dir.path(), |name, text| {
        if name == "SaveOrder.sql" {
            "CREATE PROC dbo.SaveOrder AS\n-- INSERT INTO dbo.Orders\nSELECT 1;".into()
        } else {
            text.into()
        }
    });
    let trace = success(cli(dir.path(), &["trace", "주문 저장"]));
    assert!(trace.contains("dbo.SaveOrder -> ?"));
    assert!(trace.contains("unresolved 1"));
    assert!(!trace.contains("dbo.Orders"));
}

#[test]
fn bad_queries_do_not_replace_a_saved_graph() {
    let dir = tempdir().unwrap();
    success(cli(dir.path(), &["trace", "주문 저장", "--root", ORDER]));
    let error = cli(dir.path(), &["impact", "Missing"]);
    assert!(!error.status.success());
    assert!(String::from_utf8_lossy(&error.stderr).contains("not found"));
    let db = Connection::open(dir.path().join("dominomap.sqlite3")).unwrap();
    assert!(
        db.query_row("SELECT 1 FROM nodes WHERE name='dbo.Orders'", [], |r| r
            .get::<_, i64>(0))
            .is_ok()
    );
}

#[test]
fn does_not_choose_between_conflicting_command_assignments() {
    let dir = tempdir().unwrap();
    sample(dir.path(), |_, text| {
        text.replace(
            "this._adapter.InsertCommand.CommandText = \"dbo.SaveOrder\";",
            concat!(
                "if (useAlt) this._adapter.InsertCommand.CommandText = \"dbo.Other\";\n",
                "else this._adapter.InsertCommand.CommandText = \"dbo.SaveOrder\";"
            ),
        )
    });
    let trace = success(cli(dir.path(), &["trace", "주문 저장"]));
    assert!(!trace.contains("dbo.Orders"));
    assert!(trace.contains("unresolved 1"));
}
