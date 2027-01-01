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

fn caller(root: &Path, name: &str, body: &str) {
    fs::write(
        root.join(format!("{name}.cs")),
        format!(
            r#"namespace Demo {{
    class {name} {{
        private Hub hub;
        private Other other;
        private bool ready;
        public void Run() {{ {body} }}
    }}
}}"#
        ),
    )
    .unwrap();
    fs::write(
        root.join(format!("{name}Screen.cs")),
        format!(
            r#"namespace Demo {{
    class {name}Screen {{
        private {name} caller;
        void Prepare() {{ this.btn.Text = "{name}"; this.btn.Click += Click; }}
        void Click() {{ caller.Run(); }}
    }}
}}"#
        ),
    )
    .unwrap();
}

const HUB: &str = r#"namespace Demo {
    class Hub {
        public void Read(int intValue) {}
        public void Read(long longValue) {}
        public void Read(string text) {}
        public void Pending(bool flag) {}
        public void Choose(int count) {}
        public void Choose(string text) {}
    }
}"#;

#[test]
fn hub_overload_changes_preserve_same_line_sibling_calls_and_evidence() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let index = root.join("dominomap.sqlite3");
    let hub = root.join("Hub.cs");
    fs::write(&hub, HUB).unwrap();
    fs::write(
        root.join("Other.cs"),
        "namespace Demo { class Other { public void Stay() {} } }",
    )
    .unwrap();
    // The two sites share overload decisions but have opposite guards.
    for (name, body) in [
        (
            "North",
            r#"if (ready) hub.Read(7); else hub.Read("fixture-text"); other.Stay();"#,
        ),
        (
            "South",
            r#"if (ready) hub.Read("fixture-text"); else hub.Read(7); other.Stay();"#,
        ),
    ] {
        caller(root, name, body);
        assert!(trace(root, &index, name).contains("Demo.Hub.Read(int)\tconfirmed"));
    }
    caller(root, "Flag", "hub.Read(true); other.Stay();");
    assert!(trace(root, &index, "Flag").contains("No compatible method signature"));
    caller(root, "Choice", "hub.Choose(unknownValue); other.Stay();");
    let ambiguous = trace(root, &index, "Choice");
    assert!(ambiguous.contains("Demo.Hub.Choose(int)\tinferred"));
    assert!(ambiguous.contains("Demo.Hub.Choose(string)\tinferred"));

    let db = Connection::open(&index).unwrap();
    let summarized: i64 = db
        .query_row(
            "SELECT count(*) FROM files f JOIN csharp_method_calls c ON f.hash=c.hash
             WHERE f.path IN ('North.cs','South.cs','Flag.cs','Choice.cs')
               AND CAST(c.calls AS TEXT) <> 'null'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(summarized, 4);
    db.execute_batch(
        "CREATE TRIGGER keep_sibling_edge BEFORE DELETE ON edges
         WHEN old.to_id IN (SELECT id FROM nodes WHERE name='Demo.Other.Stay')
         BEGIN SELECT RAISE(ABORT, 'unchanged same-line edge deleted'); END;",
    )
    .unwrap();
    let siblings = || {
        db.prepare(
            "SELECT e.rowid FROM edges e JOIN nodes n ON n.id=e.to_id
             WHERE n.name='Demo.Other.Stay' ORDER BY e.rowid",
        )
        .unwrap()
        .query_map([], |row| row.get::<_, i64>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
    };
    let original = siblings();
    assert_eq!(original.len(), 4);

    let surviving = HUB
        .replace("public void Read(int intValue) {}", "")
        .replace("public void Choose(int count) {}", "");
    fs::write(&hub, &surviving).unwrap();
    for (name, number_guard, text_guard) in [
        ("North", "if ready", "else of ready"),
        ("South", "else of ready", "if ready"),
    ] {
        let changed = compare(root, &index, name);
        let number = changed
            .lines()
            .find(|line| line.contains("Demo.Hub.Read(long)\tconfirmed"))
            .unwrap();
        assert!(number.contains(number_guard) && number.contains("parameters (longValue)"));
        let text = changed
            .lines()
            .find(|line| line.contains("Demo.Hub.Read(string)\tconfirmed"))
            .unwrap();
        assert!(text.contains(text_guard));
        assert!(!changed.contains("fixture-text"));
    }
    let choice = compare(root, &index, "Choice");
    assert!(choice.contains("Demo.Hub.Choose\tconfirmed"));
    assert!(!choice.contains("Demo.Hub.Choose(int)"));
    assert_eq!(siblings(), original);

    fs::write(&hub, surviving.replace("Pending", "Read")).unwrap();
    let resolved = compare(root, &index, "Flag");
    assert!(resolved.contains("Demo.Hub.Read(bool)\tconfirmed"));
    assert!(!resolved.contains("No compatible method signature"));
    assert_eq!(siblings(), original);

    fs::remove_file(hub).unwrap();
    for (name, method) in [
        ("North", "Read"),
        ("South", "Read"),
        ("Flag", "Read"),
        ("Choice", "Choose"),
    ] {
        let deleted = compare(root, &index, name);
        assert!(deleted.contains(&format!("No matching definition for Hub.{method}")));
        assert!(deleted.contains("Demo.Other.Stay\tconfirmed"));
    }
    assert_eq!(siblings(), original);
}

#[test]
fn an_unresolved_local_call_can_switch_to_a_referenced_project() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let index = root.join("dominomap.sqlite3");
    let hub = root.join("Hub.cs");
    let lib = root.join("Lib");
    fs::create_dir(&lib).unwrap();
    fs::write(
        root.join("App.csproj"),
        r#"<Project><ProjectReference Include="Lib/Lib.csproj" /></Project>"#,
    )
    .unwrap();
    fs::write(lib.join("Lib.csproj"), "<Project/>").unwrap();
    fs::write(
        lib.join("Hub.cs"),
        "namespace Demo { public class Hub { public void Read(int number) {} } }",
    )
    .unwrap();
    let local = "namespace Demo { class Hub { public void Read(string text) {} } }";
    fs::write(&hub, local).unwrap();
    caller(root, "Number", "hub.Read(7);");
    assert!(trace(root, &index, "Number").contains("No compatible method signature"));

    fs::write(&hub, local.replace("Read", "Keep")).unwrap();
    let changed = compare(root, &index, "Number");
    assert!(changed.contains("[Lib/Lib.csproj] Demo.Hub.Read\tconfirmed"));
    assert!(changed.contains("parameters (number)"));
    assert!(!changed.contains("No compatible method signature"));
}
