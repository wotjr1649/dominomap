//! Links that cannot be followed must stay visible. Every source here is invented.
use std::{fs, path::Path, process::Command};

use tempfile::tempdir;

fn run(root: &Path, db: &Path, args: &[&str]) -> (bool, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_dominomap"))
        .current_dir(root)
        .args(args)
        .arg("--details")
        .arg("--db")
        .arg(db)
        .output()
        .unwrap();
    (
        output.status.success(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

fn ok(root: &Path, args: &[&str]) -> (String, String) {
    let (success, out, err) = run(root, &root.join("dominomap.sqlite3"), args);
    assert!(success, "{err}");
    (out, err)
}

// A refreshed index and a new one must describe the same sources.
fn refreshed(root: &Path, args: &[&str]) -> (String, String) {
    let incremental = ok(root, args);
    let fresh = tempdir().unwrap();
    let (success, out, err) = run(root, &fresh.path().join("fresh.sqlite3"), args);
    assert!(success, "{err}");
    assert_eq!(incremental, (out, err));
    incremental
}

fn write(root: &Path, name: &str, text: &str) {
    fs::write(root.join(name), text).unwrap();
}

const SHELF: &str = "CREATE TABLE dbo.Shelf (id int);\nGO\n";

#[test]
fn a_damaged_batch_keeps_its_neighbours_and_is_reported() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let damaged = format!(
        "{SHELF}CREATE PROC dbo.Good AS\nSELECT id FROM dbo.Shelf;\nGO\n\
         CREATE PROC dbo.Lost AS\nBEGIN\nUPDATE dbo.Shelf SET id = 1;\nGO\n\
         CREATE PROC dbo.After AS\nDELETE FROM dbo.Shelf;\n"
    );
    write(root, "Case.sql", &damaged);
    let (out, err) = ok(root, &["impact", "dbo.Shelf"]);
    assert!(
        out.contains("dbo.Good") && out.contains("dbo.After"),
        "{out}"
    );
    assert!(out.contains("unread SQL parts 1"), "{out}");
    assert!(
        err.contains("unread\tSQL syntax error at column 1\tCase.sql\t7"),
        "{err}"
    );
    // The count is visible on a path that does not touch the damaged batch.
    write(root, "Other.sql", "CREATE TABLE dbo.Lamp (id int);\n");
    let (out, _) = refreshed(root, &["impact", "dbo.Lamp"]);
    assert!(out.contains("unread SQL parts 1"), "{out}");
    let (out, err) = refreshed(root, &["find", "Lamp"]);
    assert!(out.contains("unread SQL parts 1"), "{out}");
    assert!(err.contains("\tCase.sql\t"), "{err}");
    write(
        root,
        "Case.sql",
        &damaged.replace("id = 1;", "id = 1;\nEND"),
    );
    let (out, err) = refreshed(root, &["impact", "dbo.Shelf"]);
    assert!(
        out.contains("dbo.Lost") && !out.contains("unread"),
        "{out}{err}"
    );
    write(root, "Case.sql", &damaged);
    ok(root, &["impact", "dbo.Lamp"]);
    fs::remove_file(root.join("Case.sql")).unwrap();
    let (out, _) = refreshed(root, &["impact", "dbo.Lamp"]);
    assert!(!out.contains("unread"), "{out}");
}

#[test]
fn a_damaged_header_or_table_is_reported_with_its_line() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "Table.sql",
        "CREATE TABLE dbo.Bent (id int,, qty int);\n",
    );
    write(
        root,
        "Head.sql",
        "\nCREATE PROC dbo.P3 @a int, AS DELETE dbo.Bent;\n",
    );
    let (out, err) = ok(root, &["impact", "dbo.Bent"]);
    assert!(out.contains("unread SQL parts 2"), "{out}");
    assert!(
        err.contains("\tHead.sql\t2") && err.contains("\tTable.sql\t1"),
        "{err}"
    );
    let (success, _, err) = run(root, &root.join("dominomap.sqlite3"), &["impact", "dbo.P3"]);
    assert!(!success);
    assert!(
        err.contains("unread SQL parts 2") && err.contains("\tHead.sql\t2"),
        "{err}"
    );
}

const PANEL: &str = r#"namespace Demo {
    partial class Panel {
        private Validator validator;
        void Init() {
            this.btnSave.Text = "Save order";
            this.btnSave.Click += OnAudit;
            this.btnSave.Click += OnSave;
        }
        void OnAudit(object sender, EventArgs e) { audit.Record("save"); }
        void OnSave(object sender, EventArgs e) {
            validator.Check();
            OrderRepository.Store(1);
            var repo = RepositoryFactory.Create();
            repo.Store(2);
            Task.Run(() => validator.Commit());
            void Retry() { validator.Again(); }
            Retry();
            validator?.Maybe();
        }
    }
}"#;

const SERVICES: &str = r#"namespace Demo {
    class Validator {
        public void Check() {}
        public void Commit() {}
        public void Again() {}
        public void Maybe() {}
        public void Extra() {}
    }
    class Audit { public void Record(string note) {} }
    class OrderRepository { public static void Store(int id) {} }
}"#;

const EXTRA: &str = r#"namespace Demo {
    partial class Panel {
        void Late() {
            this.btnSave.Click += OnExtra;
            this.btnSave.Click += (s, args) => validator.Extra();
        }
        void OnExtra(object sender, EventArgs e) { validator.Check(); }
    }
}"#;

#[test]
fn every_handler_and_hidden_call_is_followed_or_reported() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "Panel.cs", PANEL);
    write(root, "Panel.Extra.cs", EXTRA);
    write(root, "Services.cs", SERVICES);
    let (out, _) = ok(root, &["trace", "Save order"]);
    for handler in [
        "Demo.Panel.OnAudit",
        "Demo.Panel.OnSave",
        "Demo.Panel.OnExtra",
    ] {
        assert!(
            out.contains(&format!("Save order\t{handler}\tconfirmed")),
            "{out}"
        );
    }
    assert!(out.contains("Demo.Validator.Extra\tconfirmed"), "{out}");
    for inside in ["Commit", "Again"] {
        assert!(
            out.contains(&format!("Demo.Validator.{inside}\tinferred")),
            "{out}"
        );
    }
    assert!(out.contains("Demo.Validator.Maybe\tconfirmed"), "{out}");
    for receiver in ["audit.Record", "OrderRepository.Store", "repo.Store"] {
        let reason = format!("Receiver type unknown for {receiver}");
        assert!(
            out.lines()
                .any(|l| l.contains(&reason) && l.contains("unresolved") && l.contains("Panel.cs")),
            "{receiver}: {out}"
        );
    }
    // Calls that no scanned method answers to stay out.
    assert!(
        !out.contains("Task.Run") && !out.contains("RepositoryFactory"),
        "{out}"
    );
    assert!(!out.contains("Retry\t"), "{out}");
}

#[test]
fn method_names_elsewhere_decide_unknown_receivers_in_untouched_callers() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "Panel.cs",
        r#"class Panel {
            void Init() { this.btn.Text = "Send"; this.btn.Click += Go; }
            void Go() { var gate = Gates.Open(); gate.Dispatch(); }
        }"#,
    );
    let parcel = |name: &str| format!("class Parcel {{ public void {name}() {{}} }}");
    write(root, "Parcel.cs", &parcel("Hold"));
    let reason = "Receiver type unknown for gate.Dispatch";
    assert!(!ok(root, &["trace", "Send"]).0.contains(reason));
    for (name, reported) in [("Dispatch", true), ("Hold", false), ("Dispatch", true)] {
        write(root, "Parcel.cs", &parcel(name));
        let (out, _) = refreshed(root, &["trace", "Send"]);
        assert_eq!(out.contains(reason), reported, "{name}: {out}");
    }
    write(root, "Parcel.cs", "class Parcel {}");
    assert!(!refreshed(root, &["trace", "Send"]).0.contains(reason));
    write(
        root,
        "Courier.cs",
        "class Courier { public void Dispatch() {} }",
    );
    assert!(refreshed(root, &["trace", "Send"]).0.contains(reason));
    fs::remove_file(root.join("Courier.cs")).unwrap();
    assert!(!refreshed(root, &["trace", "Send"]).0.contains(reason));
}

const LOOKUP: &str = r#"class Panel {
    private Adapter adapter;
    void Init() { this.btn.Text = "Look"; this.btn.Click += Go; }
    void Go() { adapter.Fill(); }
}
class Adapter {
    private SqlDataAdapter data;
    void Init() {
        this.data.SelectCommand.CommandType = CommandType.StoredProcedure;
        this.data.SelectCommand.CommandText = "dbo.Pick";
    }
    public void Fill() { data.Fill(); }
}"#;

// The tables an execution of @s can reach, and whether one stays unknown.
fn dynamic(reader: &str, body: &str) -> (Vec<&'static str>, bool) {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "Panel.cs", LOOKUP);
    let sql = format!(
        "CREATE TABLE dbo.A (id int);\nCREATE TABLE dbo.B (id int);\nCREATE TABLE dbo.T (x int);\nGO\n\
         CREATE PROC dbo.Pick @f int AS\nDECLARE @s nvarchar(max);\n\
         SET @s = N'SELECT * FROM dbo.A';\n{body}\nEXEC(@s);\n"
    );
    write(root, "Pick.sql", &sql);
    let (out, _) = ok(root, &["trace", "Look", "--sql-parser", reader]);
    let found = ["dbo.A", "dbo.B"]
        .into_iter()
        .filter(|table| out.contains(&format!("dbo.Pick\t{table}\tinferred")))
        .collect();
    (found, out.contains("target not resolved"))
}

#[test]
fn branches_loops_and_other_assignments_keep_every_value() {
    const B: &str = "SET @s = N'SELECT * FROM dbo.B'";
    let both = (vec!["dbo.A", "dbo.B"], false);
    let either = (vec!["dbo.A"], true);
    let cases = [
        (format!("IF @f = 1 UPDATE dbo.T SET x = 1 ELSE {B};"), &both),
        (
            format!("IF @f = 1 INSERT INTO dbo.T SELECT 1 ELSE {B};"),
            &both,
        ),
        (
            format!("IF @f = 1 SELECT CASE WHEN x = 1 THEN 2 END FROM dbo.T ELSE {B};"),
            &both,
        ),
        (format!("IF @f = 1 EXEC dbo.Other ELSE {B};"), &both),
        (
            format!("IF @f = 1 WITH c AS (SELECT 1 x) SELECT * FROM c ELSE {B};"),
            &both,
        ),
        (
            format!("WHILE @f > 0 BEGIN {B}; SET @f = @f - 1; END"),
            &both,
        ),
        (format!("WHILE @f > 0 {B};"), &both),
        (
            format!(
                "WHILE @f > 0 BEGIN {B}; IF @f = 2 BREAK; SET @s = N'SELECT * FROM dbo.A'; END"
            ),
            &both,
        ),
        ("SELECT TOP 1 @s = Sql FROM dbo.Cfg;".into(), &either),
        (
            "SELECT TOP (1) @f = 1, @s = Sql FROM dbo.Cfg;".into(),
            &either,
        ),
        (
            "SELECT @f = CASE WHEN x = 1 THEN 2 END, @s = Sql FROM dbo.T;".into(),
            &either,
        ),
        (
            "DECLARE c CURSOR FOR SELECT Sql FROM dbo.Cfg; OPEN c; FETCH NEXT FROM c INTO @s;"
                .into(),
            &either,
        ),
        ("UPDATE dbo.T SET x = 1, @s = Sql;".into(), &either),
        ("EXEC @s = dbo.Other;".into(), &(vec![], true)),
    ];
    for reader in ["tree-sitter", "legacy"] {
        for (body, expected) in &cases {
            assert_eq!(&dynamic(reader, body), *expected, "{reader}: {body}");
        }
        // A form that is not understood leaves nothing stale behind.
        assert_eq!(dynamic(reader, "SET @s -= 1;"), (vec![], true), "{reader}");
        // A second pass through a loop sees the value left by the first.
        assert_eq!(
            dynamic(
                reader,
                &format!("WHILE @f > 0 BEGIN EXEC(@s); {B}; END SET @s = N'SELECT * FROM dbo.A';")
            ),
            (vec!["dbo.A", "dbo.B"], false),
            "{reader}"
        );
    }
}
