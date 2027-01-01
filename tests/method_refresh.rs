use std::{fs, path::Path, process::Command};

use rusqlite::Connection;
use tempfile::tempdir;

fn trace(root: &Path, db: &Path, label: &str) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_dominomap"))
        .current_dir(root)
        .args(["trace", label, "--details", "--db"])
        .arg(db)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

fn compare(root: &Path, db: &Path, label: &str) -> String {
    let fresh = tempdir().unwrap();
    let actual = trace(root, db, label);
    assert_eq!(
        actual,
        trace(root, &fresh.path().join("fresh.sqlite3"), label)
    );
    actual
}

fn panel(root: &Path, name: &str, call: &str) {
    fs::write(
        root.join(format!("{name}.cs")),
        format!(
            r#"namespace Demo {{
    partial class {name} {{
        void Prepare() {{
            this.btn.Text = "{name}";
            this.btn.Click += Click;
        }}
        void Click(object sender, EventArgs e) {{ hub.{call}; }}
    }}
}}"#
        ),
    )
    .unwrap();
    fs::write(
        root.join(format!("{name}.Fields.cs")),
        format!("namespace Demo {{ partial class {name} {{ private Hub hub; }} }}"),
    )
    .unwrap();
}

#[test]
fn a_hub_body_edit_keeps_inbound_and_sibling_edges() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let file = root.join("Hub.cs");
    let index = root.join("dominomap.sqlite3");
    let hub = r#"namespace Demo {
    class Hub {
        private Target target;
        public void Submit() { target.First("fixture-private-literal"); }
        public void Preview() { target.Review(); }
    }
    class Target {
        public void First(string text) {}
        public void Later(string text) {}
        public void Review() {}
    }
}"#;
    fs::write(&file, hub).unwrap();
    panel(root, "North", "Submit()");
    panel(root, "South", "Submit()");
    panel(root, "Review", "Preview()");
    for name in ["North", "South"] {
        assert!(trace(root, &index, name).contains("Demo.Target.First\tconfirmed"));
    }
    let preview = trace(root, &index, "Review");
    assert!(preview.contains("Demo.Target.Review\tconfirmed"));

    let db = Connection::open(&index).unwrap();
    db.execute_batch(
        "DROP TABLE csharp_method_calls;
         CREATE TRIGGER protect_retained_edges BEFORE DELETE ON edges
         WHEN old.to_id IN (SELECT id FROM nodes WHERE name='Demo.Hub.Submit')
           OR old.from_id IN (SELECT id FROM nodes WHERE name='Demo.Hub.Preview')
         BEGIN SELECT RAISE(ABORT, 'retained edge deleted'); END;",
    )
    .unwrap();
    let retained = || {
        db.prepare(
            "SELECT e.rowid FROM edges e
             JOIN nodes a ON a.id=e.from_id JOIN nodes b ON b.id=e.to_id
             WHERE b.name='Demo.Hub.Submit' OR a.name='Demo.Hub.Preview'
             ORDER BY e.rowid",
        )
        .unwrap()
        .query_map([], |row| row.get::<_, i64>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
    };
    let original = retained();
    assert_eq!(original.len(), 3);
    fs::write(&file, hub.replace("target.First", "target.Later")).unwrap();
    for name in ["North", "South"] {
        let result = compare(root, &index, name);
        assert!(result.contains("Demo.Target.Later\tconfirmed"));
        assert!(!result.contains("Demo.Target.First"));
    }
    assert_eq!(compare(root, &index, "Review"), preview);
    assert_eq!(retained(), original);

    let missing: i64 = db
        .query_row(
            "SELECT count(*) FROM files f WHERE path LIKE '%.cs' AND NOT EXISTS
         (SELECT 1 FROM csharp_method_calls c WHERE c.hash=f.hash AND c.calls IS NOT NULL)",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(missing, 0);
    let summaries: i64 = db
        .query_row(
            "SELECT count(*) FROM csharp_method_calls
         WHERE CAST(calls AS TEXT) LIKE '%fixture-private-literal%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(summaries, 0);
}

#[test]
fn method_declarations_resolve_missing_calls_and_relabel_remaining_overloads() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let file = root.join("Hub.cs");
    let index = root.join("dominomap.sqlite3");
    panel(root, "Number", "Read(7)");
    panel(root, "Text", r#"Read("item")"#);
    let only_text = r#"namespace Demo {
    class Hub {
        public void Spare(int id) {}
        public void Read(string text) {}
    }
}"#;
    fs::write(&file, only_text).unwrap();
    assert!(trace(root, &index, "Number").contains("No compatible method signature"));
    assert!(trace(root, &index, "Text").contains("Demo.Hub.Read\tconfirmed"));

    let both = only_text.replace("Spare", "Read");
    fs::write(&file, &both).unwrap();
    assert!(compare(root, &index, "Number").contains("Demo.Hub.Read(int)\tconfirmed"));
    assert!(compare(root, &index, "Text").contains("Demo.Hub.Read(string)\tconfirmed"));

    fs::write(&file, both.replace("public void Read(int id) {}", "")).unwrap();
    assert!(compare(root, &index, "Number").contains("No compatible method signature"));
    assert!(compare(root, &index, "Text").contains("Demo.Hub.Read\tconfirmed"));
    fs::remove_file(file).unwrap();
    for name in ["Number", "Text"] {
        assert!(compare(root, &index, name).contains("No matching definition for Hub.Read"));
    }
}
