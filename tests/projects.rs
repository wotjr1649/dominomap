use std::{fs, path::Path, process::Command};

use rusqlite::Connection;
use tempfile::tempdir;

fn trace(dir: &Path, label: &str) -> String {
    trace_with_db(dir, label, &dir.join("dominomap.sqlite3"))
}

fn trace_with_db(dir: &Path, label: &str, db: &Path) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_dominomap"))
        .current_dir(dir)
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

fn trace_with_rebuild(root: &Path, label: &str) -> String {
    let incremental = trace(root, label);
    let fresh = tempdir().unwrap();
    assert_eq!(
        incremental,
        trace_with_db(root, label, &fresh.path().join("fresh.sqlite3"))
    );
    incremental
}

const ACTIONS: &str = r#"namespace Demo {
    public class Actions {
        public void Show(int id) {}
        public void Show(string title) {}
        public void Pick(int id, string name, int count) {}
        public void Pick(long id, object name, long count) {}
    }
}"#;

fn panel(label: &str, call: &str) -> String {
    format!(
        r#"namespace Demo {{
        partial class Panel {{
            private Actions actions;
            void Prepare() {{
                this.btn.Text = "{label}";
                this.btn.Click += Click;
            }}
            void Click(object sender, EventArgs e) {{ actions.{call}; }}
        }}
    }}"#
    )
}

#[test]
fn shared_sources_keep_their_project_and_argument_context() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("Actions.cs"), ACTIONS).unwrap();
    for (name, call) in [("North", "Show(1)"), ("South", r#"Show("item")"#)] {
        let p = root.join(name);
        fs::create_dir(&p).unwrap();
        fs::write(
            p.join("App.csproj"),
            r#"<Project><ItemGroup>
            <Compile Include="Panel.cs" /><Compile Include="..\Actions.cs" />
        </ItemGroup></Project>"#,
        )
        .unwrap();
        fs::write(p.join("Panel.cs"), panel(name, call)).unwrap();
    }
    let a = trace(root, "North");
    assert!(a.contains("[North/App.csproj] Demo.Actions.Show(int)\tconfirmed"));
    assert!(!a.contains("South/") && !a.contains("Show(string)"));
    let b = trace(root, "South");
    assert!(b.contains("[South/App.csproj] Demo.Actions.Show(string)\tconfirmed"));
    assert!(!b.contains("North/"));
    fs::write(
        root.join("North/Panel.cs"),
        panel("North", "Show(sender.Value)"),
    )
    .unwrap();
    let amb = trace(root, "North");
    for arg in ["int", "string"] {
        assert!(amb.contains(&format!("Show({arg})\tinferred")));
    }
    assert!(!amb.contains("South/"));
    let db = Connection::open(root.join("dominomap.sqlite3")).unwrap();
    let paths: i64 = db
        .query_row("SELECT count(*) FROM files", [], |r| r.get(0))
        .unwrap();
    let contents: i64 = db
        .query_row("SELECT count(*) FROM contents", [], |r| r.get(0))
        .unwrap();
    assert_eq!((paths, contents), (5, 4));
    drop(db);

    fs::write(
        root.join("Actions.cs"),
        ACTIONS.replace("Show(string title)", "Display(string title)"),
    )
    .unwrap();
    assert!(trace_with_rebuild(root, "North").contains("Demo.Actions.Show\tconfirmed"));
    assert!(trace_with_rebuild(root, "South").contains("No compatible method signature"));
    fs::remove_file(root.join("Actions.cs")).unwrap();
    for name in ["North", "South"] {
        assert!(trace_with_rebuild(root, name).contains("No matching definition for Actions.Show"));
    }
}

#[test]
fn a_known_incompatible_argument_cannot_win_by_counting_exact_matches() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("Actions.cs"), ACTIONS).unwrap();
    fs::write(
        root.join("Panel.cs"),
        panel("Pick", "Pick(1, new object(), 2)"),
    )
    .unwrap();
    let answer = trace(root, "Pick");
    assert!(answer.contains("Pick(long,object,long)"));
    assert!(!answer.contains("Pick(int,string,int)"));
}

#[test]
fn older_indexes_recover_global_constructor_use_across_unrelated_projects() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    for name in ["Client", "Factory"] {
        fs::create_dir(root.join(name)).unwrap();
        fs::write(root.join(name).join("App.csproj"), "<Project/>").unwrap();
    }
    fs::write(root.join("Client/Panel.cs"), panel("Home", "Show(5)")).unwrap();
    let widget = root.join("Client/Widget.cs");
    let factory = root.join("Factory/Factory.cs");
    let source = "class Widget { public Widget() { this.Load(); } void Load() {} }";
    fs::write(&widget, source).unwrap();
    fs::write(
        &factory,
        "class Factory { void Create() { var w = new Widget(); } }",
    )
    .unwrap();
    let db = root.join("dominomap.sqlite3");
    trace(root, "Home");
    let count = |file: &Path| {
        Connection::open(file)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM edges WHERE file='Client/Widget.cs'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
    };
    assert_eq!(count(&db), 1);
    // Simulate a database from before the optional C# summaries.
    Connection::open(&db)
        .unwrap()
        .execute_batch("DROP TABLE csharp_constructors; DROP TABLE csharp_classes; DROP TABLE csharp_signatures")
        .unwrap();
    fs::write(&widget, source.replace("Load", "Refresh")).unwrap();
    trace(root, "Home");
    assert_eq!(count(&db), 1);
    let missing: i64 = Connection::open(&db)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM files WHERE path LIKE '%.cs' AND (
                    hash NOT IN (SELECT hash FROM csharp_constructors)
                    OR hash NOT IN (SELECT hash FROM csharp_classes WHERE links IS NOT NULL)
                    OR hash NOT IN (SELECT hash FROM csharp_signatures WHERE signatures IS NOT NULL)
                )",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(missing, 0);
    fs::remove_file(factory).unwrap();
    trace(root, "Home");
    let fresh = root.join("fresh.sqlite3");
    trace_with_db(root, "Home", &fresh);
    assert_eq!(count(&db), count(&fresh));
    assert_eq!(count(&db), 0);
}

#[test]
fn class_edits_relink_callers_and_preserve_a_shared_dependency() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let panel_a = panel("Screen A", "Show(5)")
        .replace("partial class Panel", "partial class ScreenA")
        .replace("private Actions actions;", "")
        .replace("actions.Show(5);", "shared.Use(); actions.Show(5);");
    fs::write(root.join("ScreenA.cs"), panel_a).unwrap();
    fs::write(
        root.join("ScreenA.Fields.cs"),
        "namespace Demo { partial class ScreenA { private Shared shared; private Actions actions; } }",
    )
    .unwrap();
    let panel_b = panel("Screen B", "Use()")
        .replace("partial class Panel", "partial class ScreenB")
        .replace("Actions actions", "Shared actions");
    fs::write(root.join("ScreenB.cs"), panel_b).unwrap();
    fs::write(
        root.join("Shared.cs"),
        "namespace Demo { class Shared { public void Use() { this.Load(); } void Load() {} } }",
    )
    .unwrap();
    let late = root.join("Late.cs");
    fs::write(&late, ACTIONS.replace("class Actions", "class Other")).unwrap();

    let before_a = trace(root, "Screen A");
    assert!(before_a.contains("No matching definition for Actions.Show"));
    assert!(before_a.contains("Demo.Shared.Use\tconfirmed"));
    let before_b = trace(root, "Screen B");
    assert!(before_b.contains("Demo.Shared.Load\tconfirmed"));
    let db = Connection::open(root.join("dominomap.sqlite3")).unwrap();
    let retained = || {
        db.prepare("SELECT id FROM nodes WHERE file IN ('ScreenB.cs','Shared.cs') ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get::<_, i64>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    let original_ids = retained();
    assert!(!original_ids.is_empty());
    let declarations: Vec<u8> = db
        .query_row(
            "SELECT signatures FROM csharp_signatures JOIN files USING(hash)
         WHERE path='ScreenB.cs'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let declarations = String::from_utf8(declarations).unwrap();
    assert!(declarations.contains("Click") && declarations.contains("sender"));
    assert!(!declarations.contains("Screen B") && !declarations.contains("Use"));
    db.execute_batch(
        "CREATE TRIGGER preserve_unrelated_edge BEFORE DELETE ON edges
         WHEN old.file IN ('ScreenB.cs','Shared.cs')
         BEGIN SELECT RAISE(ABORT, 'retained edge deleted'); END;",
    )
    .unwrap();

    fs::write(&late, ACTIONS).unwrap();
    let resolved = trace_with_rebuild(root, "Screen A");
    assert!(resolved.contains("Demo.Actions.Show(int)\tconfirmed"));
    assert!(resolved.contains("Late.cs"));
    assert_eq!(trace_with_rebuild(root, "Screen B"), before_b);
    assert_eq!(retained(), original_ids);

    fs::remove_file(late).unwrap();
    assert_eq!(trace_with_rebuild(root, "Screen A"), before_a);
    assert_eq!(trace_with_rebuild(root, "Screen B"), before_b);
    assert_eq!(retained(), original_ids);
}

#[test]
fn references_limit_candidates_and_relink_after_a_project_edit() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    for project in ["East", "West"] {
        let p = root.join(project);
        fs::create_dir(&p).unwrap();
        fs::write(
            p.join("Lib.csproj"),
            r#"<Project Sdk="Microsoft.NET.Sdk" />"#,
        )
        .unwrap();
        fs::write(p.join("Actions.cs"), ACTIONS).unwrap();
    }
    fs::write(root.join("Panel.cs"), panel("Filter", "Show(5)")).unwrap();
    let app = root.join("App.csproj");
    fs::write(
        &app,
        r#"<Project><ProjectReference Include="East/Lib.csproj" /></Project>"#,
    )
    .unwrap();
    let first = trace(root, "Filter");
    assert!(first.contains("[East/Lib.csproj] Demo.Actions.Show(int)\tconfirmed"));
    assert!(!first.contains("West/"));
    fs::write(
        &app,
        r#"<Project>
        <ProjectReference Include="East/Lib.csproj" />
        <ProjectReference Include="West/Lib.csproj" />
    </Project>"#,
    )
    .unwrap();
    let both = trace(root, "Filter");
    for side in ["East", "West"] {
        assert!(both.contains(&format!(
            "[{side}/Lib.csproj] Demo.Actions.Show(int)\tinferred"
        )));
        assert!(both.contains(&format!("{side}/Actions.cs")));
    }
    fs::write(
        &app,
        r#"<Project><ProjectReference Include="West/Lib.csproj" /></Project>"#,
    )
    .unwrap();
    let west = trace_with_rebuild(root, "Filter");
    assert!(west.contains("[West/Lib.csproj] Demo.Actions.Show(int)\tconfirmed"));
    assert!(!west.contains("East/"));
}

#[test]
fn removing_nested_and_last_manifests_reassigns_source_owners() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let nested = root.join("Nested");
    fs::create_dir(&nested).unwrap();
    let outer = root.join("App.csproj");
    let inner = nested.join("Local.csproj");
    let sdk = r#"<Project Sdk="Microsoft.NET.Sdk" />"#;
    fs::write(&outer, sdk).unwrap();
    fs::write(&inner, sdk).unwrap();
    fs::write(nested.join("Actions.cs"), ACTIONS).unwrap();
    fs::write(nested.join("Panel.cs"), panel("Relocate", "Show(5)")).unwrap();
    assert!(
        trace(root, "Relocate").contains("[Nested/Local.csproj] Demo.Actions.Show(int)\tconfirmed")
    );

    fs::remove_file(&inner).unwrap();
    let outer_only = trace_with_rebuild(root, "Relocate");
    assert!(outer_only.contains("[App.csproj] Demo.Actions.Show(int)\tconfirmed"));
    assert!(!outer_only.contains("Local.csproj"));

    fs::remove_file(&outer).unwrap();
    let implicit = trace_with_rebuild(root, "Relocate");
    assert!(implicit.contains("\tDemo.Actions.Show(int)\tconfirmed"));
    assert!(!implicit.contains(".csproj"));
}
