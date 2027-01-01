//! Links that cannot be followed must stay visible. Every source here is invented.
use std::{fs, path::Path, process::Command};

use rusqlite::Connection;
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
    // A type name is a receiver: the static method is followed.
    assert!(
        out.contains("Demo.OrderRepository.Store\tconfirmed"),
        "{out}"
    );
    for receiver in ["audit.Record", "repo.Store"] {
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

const KEEP: &str = "CREATE TABLE dbo.Shelf (id int);\nGO\nCREATE PROC dbo.Keep AS\nINSERT INTO dbo.Shelf SELECT 1;\n";

// Rows must match a new database after every edit.
fn edited(root: &Path, name: &str, text: &str, args: &[&str]) -> String {
    write(root, name, text);
    refreshed(root, args).0
}

fn unmatched_base(out: &str, from: &str) -> usize {
    out.lines()
        .filter(|l| {
            l.starts_with(&format!("{from}\t")) && l.contains("No matching base definition")
        })
        .count()
}

#[test]
fn a_constructor_that_only_constructs_is_followed() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "Case.sql", KEEP);
    write(
        root,
        "Panel.cs",
        r#"partial class Panel {
            void Init() { this.btn.Text = "Wrap"; this.btn.Click += Go; }
            void Go() { var wrapper = new Wrapper(); }
        }"#,
    );
    write(
        root,
        "Writer.cs",
        r#"class Writer {
            private SqlDataAdapter data;
            public Writer() {
                this.data.InsertCommand.CommandType = CommandType.StoredProcedure;
                this.data.InsertCommand.CommandText = "dbo.Keep";
                data.Update(rows);
            }
        }"#,
    );
    let wrapper = |body: &str| format!("class Wrapper {{ public Wrapper() {{ {body} }} }}");
    write(root, "Wrapper.cs", &wrapper("var writer = new Writer();"));
    let (out, _) = ok(root, &["trace", "Wrap"]);
    assert!(
        out.contains("Wrapper.Wrapper\tWriter.Writer\tconfirmed") && out.contains("dbo.Shelf"),
        "{out}"
    );
    // A chain of such constructors, changed only at its far end.
    let chain = |name: &str, body: &str| format!("class {name} {{ public {name}() {{ {body} }} }}");
    write(
        root,
        "Wrapper.cs",
        &chain("Wrapper", "var outer = new Outer();"),
    );
    write(
        root,
        "Outer.cs",
        &chain("Outer", "var inner = new Inner();"),
    );
    for (body, saved) in [
        ("var writer = new Writer();", true),
        ("var plain = new Plain();", false),
        ("var writer = new Writer();", true),
    ] {
        let out = edited(root, "Inner.cs", &chain("Inner", body), &["trace", "Wrap"]);
        assert_eq!(out.contains("dbo.Shelf"), saved, "{body}: {out}");
        // With nothing at the end, the chain does not hide where the path stops.
        assert_eq!(
            out.contains("Panel.Go\t?\tunresolved"),
            !saved,
            "{body}: {out}"
        );
    }
    // A new file can give an unchanged chain something to follow.
    fs::remove_file(root.join("Inner.cs")).unwrap();
    assert!(!refreshed(root, &["trace", "Wrap"]).0.contains("dbo.Shelf"));
    let inner = chain("Inner", "var writer = new Writer();");
    let out = edited(root, "Inner.cs", &inner, &["trace", "Wrap"]);
    assert!(out.contains("dbo.Shelf"), "{out}");
    // Adding, changing and removing the only statement of a constructor.
    for (body, saved) in [
        ("", false),
        ("var writer = new Writer();", true),
        ("var other = new Other();", false),
    ] {
        let out = edited(root, "Wrapper.cs", &wrapper(body), &["trace", "Wrap"]);
        assert_eq!(out.contains("dbo.Shelf"), saved, "{body}: {out}");
    }
}

const ORDERS: &str = r#"namespace Demo {
    partial class Panel {
        void Init() { this.btn.Text = "Make"; this.btn.Click += Go; }
        void Go() {
            var child = new Child(store);
            var chain = new Chain();
            var oops = new Oops("x");
            var far = new Far();
            var split = new Split(1);
        }
    }
    class Store { public string Load() { return ""; } public string Peek() { return ""; } }
    class Base {
        public Base(string note) { ledger = note; }
        public Base(string note, int copies) { ledger = copies; }
    }
    class Chain {
        public Chain() : this(1) {}
        public Chain(int count) { total = count; }
    }
    class Oops : Exception { public Oops(string message) : base(message) {} }
    class Far : Remote { public Far() : base(1) {} }
}"#;

#[test]
fn constructor_initializers_are_followed_or_reported() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let child = |init: &str| {
        format!("namespace Demo {{ partial class Child {{ public Child(Store s){init} {{}} }} }}")
    };
    let remote = |name: &str, params: &str| {
        format!("namespace Other {{ class {name} {{ public {name}({params}) {{ seen = 1; }} }} }}")
    };
    write(root, "Orders.cs", ORDERS);
    // The base class is named in another part than the initializer.
    write(
        root,
        "Child.Base.cs",
        "namespace Demo { partial class Child : Base {} }",
    );
    write(root, "Child.cs", &child(" : base(s.Load())"));
    write(root, "Remote.cs", &remote("Remote", "int n"));
    let split = "namespace Demo { partial class Split { public Split(int n) : base(n) {} } }";
    write(root, "Split.cs", split);
    write(
        root,
        "Split.Base.cs",
        "namespace Demo { partial class Split : Faraway {} }",
    );
    let (out, _) = ok(root, &["trace", "Make"]);
    let from = "Demo.Child.Child";
    let has = |out: &str, to: &str| out.contains(&format!("{from}\t{to}\tconfirmed"));
    assert!(
        has(&out, "Demo.Store.Load") && has(&out, "Demo.Base.Base(string)"),
        "{out}"
    );
    assert!(out.contains("#002 base(s.Load())"), "{out}");
    assert!(
        out.contains("Demo.Chain.Chain()\tDemo.Chain.Chain(int)\tconfirmed"),
        "{out}"
    );
    // A base type outside the sources adds nothing.
    assert_eq!(unmatched_base(&out, "Demo.Oops.Oops"), 0, "{out}");
    // A scanned type of that name exists, but it is not followed from here.
    assert_eq!(unmatched_base(&out, "Demo.Far.Far"), 1, "{out}");

    for (init, called, base) in [
        ("", false, false),
        (" : base(\"a\")", false, true),
        (" : base(s.Peek(), 2)", false, true),
        (" : base(s.Load())", true, true),
    ] {
        let out = edited(root, "Child.cs", &child(init), &["trace", "Make"]);
        assert_eq!(has(&out, "Demo.Store.Load"), called, "{init}: {out}");
        assert_eq!(
            out.contains("Demo.Child.Child\tDemo.Base.Base("),
            base,
            "{init}: {out}"
        );
    }
    let out = edited(
        root,
        "Child.cs",
        &child(" : base(1, 2, 3)"),
        &["trace", "Make"],
    );
    assert_eq!(unmatched_base(&out, from), 1, "{out}");

    // Removing, adding or changing constructors elsewhere updates untouched callers.
    for (file, name, params, stop) in [
        ("Remote.cs", "Unrelated", "int n", "Demo.Far.Far"),
        ("Remote.cs", "Remote", "int n", "Demo.Far.Far"),
        ("Extra.cs", "Exception", "string m", "Demo.Oops.Oops"),
        ("Extra.cs", "Unrelated", "string m", "Demo.Oops.Oops"),
        ("Extra.cs", "Faraway", "int n", "Demo.Split.Split"),
        ("Extra.cs", "Unrelated", "int n", "Demo.Split.Split"),
    ] {
        let out = edited(root, file, &remote(name, params), &["trace", "Make"]);
        assert_eq!(
            unmatched_base(&out, stop),
            usize::from(name != "Unrelated"),
            "{name}: {out}"
        );
    }
    write(root, "Extra.cs", &remote("Exception", "string m"));
    refreshed(root, &["trace", "Make"]);
    fs::remove_file(root.join("Extra.cs")).unwrap();
    let (out, _) = refreshed(root, &["trace", "Make"]);
    assert_eq!(unmatched_base(&out, "Demo.Oops.Oops"), 0, "{out}");
}

#[test]
fn a_label_and_its_handler_can_be_in_different_parts() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let designer = |label: &str| {
        format!(
            "partial class Panel {{ private Button save; private Label status; \
             void InitializeComponent() {{ {label} this.save.Click += OnSave; }} }}"
        )
    };
    let part = |method: &str, label: &str| {
        format!("partial class Panel {{ void {method}() {{ this.save.Text = \"{label}\"; }} }}")
    };
    write(root, "Panel.Designer.cs", &designer(""));
    write(
        root,
        "Panel.Events.cs",
        r#"partial class Panel { void OnSave(object s, EventArgs e) { this.status.Text = "Done"; } }"#,
    );
    write(root, "Panel.cs", &part("Localize", "Go now"));
    let (out, _) = ok(root, &["trace", "Go now"]);
    assert!(out.contains("Go now\tPanel.OnSave\tconfirmed"), "{out}");
    // Text on a status field stays a written value, not a button.
    assert!(out.contains("status.Text"), "{out}");
    let missing = |label: &str| !run(root, &root.join("dominomap.sqlite3"), &["trace", label]).0;
    assert!(missing("Done"));

    // The part that sorts last wins between parts that neither declare nor wire.
    edited(root, "Panel.z.cs", &part("Later", "Zed"), &["trace", "Zed"]);
    assert!(missing("Go now"));
    edited(
        root,
        "Panel.cs",
        &part("Localize", "Go again"),
        &["trace", "Zed"],
    );
    assert!(missing("Go again"));
    // A label in the part that declares or wires the button wins over both.
    let declared = designer("this.save.Text = \"Store\";");
    edited(root, "Panel.Designer.cs", &declared, &["trace", "Store"]);
    assert!(missing("Zed"));
    edited(
        root,
        "Panel.z.cs",
        &part("Later", "Zed 2"),
        &["trace", "Store"],
    );
    edited(
        root,
        "Panel.Designer.cs",
        &designer(""),
        &["trace", "Zed 2"],
    );
    fs::remove_file(root.join("Panel.z.cs")).unwrap();
    refreshed(root, &["trace", "Go again"]);
    assert!(missing("Zed 2"));
}

#[test]
fn editing_a_derived_class_keeps_its_parents_base_link() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "Case.sql", KEEP);
    write(
        root,
        "Panel.cs",
        r#"partial class Panel {
            void Init() { this.btn.Text = "Make"; this.btn.Click += Go; }
            void Go() { var leaf = new Leaf(); }
        }"#,
    );
    write(
        root,
        "Writer.cs",
        r#"class Writer {
            private SqlDataAdapter data;
            public void Save() {
                this.data.InsertCommand.CommandType = CommandType.StoredProcedure;
                this.data.InsertCommand.CommandText = "dbo.Keep";
                data.Update(rows);
            }
        }"#,
    );
    write(
        root,
        "Root.cs",
        "class Root { protected Writer writer; public Root(int n) { writer.Save(); } }",
    );
    // The base is named in another part than the initializer.
    write(root, "Middle.Base.cs", "partial class Middle : Root {}");
    let leaf = |body: &str| format!("class Leaf : Middle {{ public Leaf() : base() {{}} {body} }}");
    for middle in [
        "public Middle() : base(1) {}",
        "public Middle() : this(2) {} public Middle(int n) : base(n) {}",
    ] {
        write(
            root,
            "Middle.cs",
            &format!("partial class Middle {{ {middle} }}"),
        );
        let linked = |out: &str| {
            out.contains("\tRoot.Root\tconfirmed")
                && out.contains("dbo.Shelf")
                && !out.contains("No matching base definition")
        };
        let out = edited(root, "Leaf.cs", &leaf(""), &["trace", "Make"]);
        assert!(linked(&out), "{middle}: {out}");
        // Only the derived class changes. Its parent is read again, the
        // grandparent only for its declarations.
        for body in ["void Idle() {}", "void Idle() { Log(); }", ""] {
            let out = edited(root, "Leaf.cs", &leaf(body), &["trace", "Make"]);
            assert!(linked(&out), "{middle} {body}: {out}");
        }
    }
}

#[test]
fn a_partial_class_does_not_store_the_text_of_its_declared_non_buttons() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "Panel.Designer.cs",
        r#"partial class Panel {
            private Button save; private TextBox password; private System.Windows.Forms.Label help;
            private Button? later;
            void InitializeComponent() {
                this.later.Text = "Later";
                this.password.Text = "unlisted-initial";
                this.help.Text = "unlisted-help";
                this.save.Click += OnSave;
            }
        }"#,
    );
    write(
        root,
        "Panel.cs",
        r#"partial class Panel {
            void OnSave(object s, EventArgs e) { this.password.Focus(); }
            void Localize() { this.save.Text = "Go now"; this.other.Text = "Kept"; }
            void Wire() { this.help.Click += OnSave; this.later.Click += OnSave; }
        }"#,
    );
    let (out, _) = ok(root, &["trace", "Go now"]);
    assert!(out.contains("Go now\tPanel.OnSave\tconfirmed"), "{out}");
    // A nullable button is still a button.
    let (out, _) = ok(root, &["trace", "Later"]);
    assert!(out.contains("Later\tPanel.OnSave\tconfirmed"), "{out}");
    let db = root.join("dominomap.sqlite3");
    let stored: String = Connection::open(&db)
        .unwrap()
        .prepare("SELECT facts FROM contents")
        .unwrap()
        .query_map([], |r| r.get::<_, Vec<u8>>(0))
        .unwrap()
        .map(|facts| String::from_utf8(facts.unwrap()).unwrap())
        .collect();
    assert!(!stored.contains("unlisted-"), "{stored}");
    // The documented limit: this label is declared in one file and wired in another.
    assert!(!run(root, &db, &["trace", "unlisted-help"]).0);
    // Text on a control that this file does not declare waits for the merge.
    assert!(stored.contains("Kept"), "{stored}");
}

#[test]
fn a_cut_off_project_file_keeps_the_last_index() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let whole = "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<!-- a > b -->\r\n\
        <Project xmlns=\"http://schemas.microsoft.com/developer/msbuild/2003\">\r\n\
        <PropertyGroup><Note><![CDATA[</Project> <]]></Note><Empty/></PropertyGroup>\r\n\
        <ItemGroup><Compile Include=\"Panel.cs\" /></ItemGroup>\r\n</Project>\r\n";
    write(root, "App.csproj", whole);
    write(
        root,
        "Panel.cs",
        r#"class Panel { void Init() { this.btn.Text = "Send"; this.btn.Click += Go; } void Go() {} }"#,
    );
    let (out, _) = ok(root, &["trace", "Send"]);
    assert!(out.contains("[App.csproj] Panel.Go\tconfirmed"), "{out}");
    let db = root.join("dominomap.sqlite3");
    let stored = fs::read(&db).unwrap();
    for cut in [
        "Include=\"Pan",
        "<ItemGroup><Comp",
        "<ItemGroup>",
        "<![CDATA[</Pro",
        "</Project",
    ] {
        let end = whole.find(cut).unwrap() + cut.len();
        write(root, "App.csproj", &whole[..end]);
        let (success, _, err) = run(root, &db, &["trace", "Send"]);
        assert!(
            !success && err.contains("Cannot analyze App.csproj"),
            "{cut}: {err}"
        );
        assert_eq!(fs::read(&db).unwrap(), stored, "{cut}");
    }
    write(root, "App.csproj", whole);
    ok(root, &["trace", "Send"]);
}

#[test]
fn a_constructor_without_an_initializer_runs_its_parameterless_base() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "Panel.cs",
        r#"namespace Demo {
    class Panel {
        void Init() { this.btn.Text = "Open sheet"; this.btn.Click += OnOpen; }
        void OnOpen(object sender, EventArgs e) { var sheet = new Sheet(); var cache = new Cache(); }
    }
    partial class Sheet { public Sheet() { } }
    class Loader { public void Load() {} public void Warm() {} }
}"#,
    );
    // The base is named in another part, and its own base is outside the sources.
    write(
        root,
        "Sheet.Base.cs",
        r#"namespace Demo {
    partial class Sheet : SheetBase { }
    class SheetBase : Form {
        Loader loader;
        public SheetBase() { loader.Load(); }
    }
    class Cache : SheetBase {
        static Loader shared;
        static Cache() { shared.Warm(); }
    }
}"#,
    );
    let (out, _) = ok(root, &["trace", "Open sheet"]);
    assert!(
        out.contains("Demo.Sheet.Sheet\tDemo.SheetBase.SheetBase\tconfirmed"),
        "{out}"
    );
    assert!(out.contains("Demo.Loader.Load"), "{out}");
    // A static constructor has no base call.
    assert!(out.contains("Demo.Loader.Warm"), "{out}");
    assert!(!out.contains("Demo.Cache.Cache\tDemo.SheetBase"), "{out}");
    assert!(!out.contains("No matching base definition"), "{out}");
    write(
        root,
        "Sheet.Base.cs",
        r#"namespace Demo {
    partial class Sheet : SheetBase { }
    class SheetBase : Form { }
}"#,
    );
    let (out, _) = refreshed(root, &["trace", "Open sheet"]);
    assert!(!out.contains("Demo.Loader.Load"), "{out}");
}

#[test]
fn a_local_function_hides_a_method_only_inside_its_block() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "Panel.cs",
        r#"namespace Demo {
    class Panel {
        void Init() { this.btn.Text = "Send"; this.btn.Click += OnSend; }
        void OnSend(object sender, EventArgs e) {
            if (ready) {
                Publish();
                void Publish() { }
            }
            Publish();
        }
        void Publish() { }
    }
}"#,
    );
    let (out, _) = ok(root, &["trace", "Send"]);
    let links: Vec<_> = out
        .lines()
        .filter(|l| l.contains("Demo.Panel.OnSend\tDemo.Panel.Publish\t"))
        .collect();
    assert_eq!(links.len(), 1, "{out}");
    assert!(links[0].ends_with("\t9"), "{out}");
}

#[test]
fn damaged_literal_sql_counts_once_for_each_damaged_line() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let procedures = "CREATE PROC dbo.Run @flag int, @cols nvarchar(max) AS\n\
         DECLARE @s nvarchar(max) = N'UPDATE dbo.Shelf SET';\n\
         IF @flag = 1 SET @s = N'DELETE dbo.Shelf WHERE (';\n\
         EXEC(@s); EXEC(@s);\n\
         EXEC sp_executesql N'SELECT id FROM dbo.Shelf\n\
         WHERE (';\n\
         EXEC(N'DELETE FROM WHERE'); EXEC(N'SELECT FROM WHERE');\n\
         EXEC(N'UPDATE dbo.Shelf SET ' + @cols);\n";
    write(root, "Shelf.sql", SHELF);
    write(root, "Run.sql", procedures);
    let (out, err) = ok(root, &["impact", "dbo.Shelf"]);
    assert!(out.contains("unread SQL parts 4"), "{out}{err}");
    let lines: Vec<_> = err
        .lines()
        .filter(|l| l.starts_with("unread\t"))
        .map(|l| {
            assert!(
                l.contains("SQL syntax error") && l.contains("\tRun.sql\t"),
                "{l}"
            );
            l.rsplit('\t').next().unwrap()
        })
        .collect();
    assert_eq!(lines, ["2", "3", "6", "7"], "{err}");
    write(
        root,
        "Run.sql",
        "CREATE PROC dbo.Run AS EXEC(N'DELETE FROM dbo.Shelf');\n",
    );
    let (out, _) = refreshed(root, &["impact", "dbo.Shelf"]);
    assert!(!out.contains("unread"), "{out}");
}

// Each class is in its own file, so that an edit elsewhere leaves the
// constructors to be read as declarations.
const OPENER: &str = r#"namespace Demo {
    class Panel {
        void Init() { this.btn.Text = "Open"; this.btn.Click += OnOpen; }
        void OnOpen(object sender, EventArgs e) { var child = new Child(); }
    }
}"#;

const LOADER: &str =
    "namespace Demo { class Loader { public void Load() {} public void Warm() {} } }";

const SHARED_BASE: &str = r#"namespace Demo {
    class BaseForm : Form {
        static Loader shared; Loader loader;
        static BaseForm() { shared.Warm(); }
        public BaseForm() { loader.Load(); }
    }
}"#;

// One confirmed link to the instance constructor, and the static one kept as inferred.
fn assert_instance_and_static(out: &str, from: &str, to: &str) {
    let found: Vec<_> = out
        .lines()
        .filter_map(|l| l.strip_prefix(&format!("{from}\t{to}()")))
        .collect();
    assert_eq!(found.len(), 2, "{out}");
    assert!(
        found.iter().any(|l| l.starts_with("\tconfirmed\t")),
        "{out}"
    );
    assert!(
        found
            .iter()
            .any(|l| l.starts_with(" static\tinferred\t") && l.contains("Static constructor")),
        "{out}"
    );
    assert!(
        out.contains(&format!("{to}() static\tDemo.Loader.Warm\t")),
        "{out}"
    );
}

// The derived constructor is judged again while its base is only declarations.
fn check_base_links(derived: &str) {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "Panel.cs", OPENER);
    write(root, "Loader.cs", LOADER);
    write(root, "Base.cs", SHARED_BASE);
    write(root, "Helper.cs", "namespace Demo { class Helper { } }");
    write(
        root,
        "Child.cs",
        &format!("namespace Demo {{ class Child : BaseForm {{ Helper helper; {derived} }} }}"),
    );
    let check = |out: &str| {
        assert_instance_and_static(out, "Demo.Child.Child", "Demo.BaseForm.BaseForm");
        assert!(
            out.contains("Demo.BaseForm.BaseForm()\tDemo.Loader.Load\t"),
            "{out}"
        );
    };
    check(&ok(root, &["trace", "Open"]).0);
    write(
        root,
        "Helper.cs",
        "namespace Demo { class Helper { int edited; } }",
    );
    check(&refreshed(root, &["trace", "Open"]).0);
}

#[test]
fn an_unwritten_base_call_goes_to_the_instance_constructor() {
    check_base_links("public Child() { }");
}

#[test]
fn a_written_base_call_goes_to_the_instance_constructor() {
    check_base_links("public Child() : base() { }");
}

#[test]
fn creating_an_object_goes_to_the_instance_constructor() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "Panel.cs", OPENER);
    write(root, "Loader.cs", LOADER);
    write(
        root,
        "Child.cs",
        r#"namespace Demo {
    class Child : Form {
        static Loader shared;
        static Child() { shared.Warm(); }
        public Child() { }
    }
}"#,
    );
    let (out, _) = ok(root, &["trace", "Open"]);
    assert_instance_and_static(&out, "Demo.Panel.OnOpen", "Demo.Child.Child");
    // Only the caller changes, so the constructors are read as declarations.
    write(root, "Panel.cs", &format!("{OPENER}\n// edited\n"));
    let (out, _) = refreshed(root, &["trace", "Open"]);
    assert_instance_and_static(&out, "Demo.Panel.OnOpen", "Demo.Child.Child");
    // Without an instance constructor, the static one is still followed as before.
    write(
        root,
        "Child.cs",
        "namespace Demo { class Child { static Loader shared; static Child() { shared.Warm(); } } }",
    );
    let (out, _) = refreshed(root, &["trace", "Open"]);
    assert!(
        out.contains("Demo.Panel.OnOpen\tDemo.Child.Child\tconfirmed"),
        "{out}"
    );
    assert!(out.contains("Demo.Child.Child\tDemo.Loader.Warm"), "{out}");
}

#[test]
fn a_static_constructor_does_not_link_to_itself() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "Panel.cs", OPENER);
    write(root, "Loader.cs", LOADER);
    write(
        root,
        "Child.cs",
        r#"namespace Demo {
    class Child {
        static Child shared; Loader loader;
        static Child() { shared = new Child(); }
        private Child() { loader.Load(); }
    }
}"#,
    );
    let (out, _) = ok(root, &["trace", "Open"]);
    assert!(
        out.contains("Demo.Child.Child() static\tDemo.Child.Child()\tconfirmed"),
        "{out}"
    );
    assert!(
        !out.contains("Demo.Child.Child() static\tDemo.Child.Child() static"),
        "{out}"
    );
}

// Two referenced libraries declare the same type. One has only a static constructor.
fn check_competing_types(instance_side: &str) -> String {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let reference =
        |name: &str| format!(r#"<ProjectReference Include="..\\{name}\\{name}.csproj" />"#);
    for name in ["App", "Quiet", "Built"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    write(
        root,
        "App/App.csproj",
        &format!(
            "<Project><ItemGroup>{}{}</ItemGroup></Project>",
            reference("Quiet"),
            reference("Built")
        ),
    );
    write(root, "Quiet/Quiet.csproj", "<Project/>");
    write(root, "Built/Built.csproj", "<Project/>");
    write(root, "App/Panel.cs", OPENER);
    write(root, "App/Loader.cs", LOADER);
    write(
        root,
        "Quiet/Child.cs",
        "namespace Demo { public class Child { static Child() { Warm(); } static void Warm() { } } }",
    );
    write(
        root,
        "Built/Child.cs",
        &format!(
            "namespace Demo {{ public class Child {{ {instance_side} static void Warm() {{ }} void Load() {{ }} }} }}"
        ),
    );
    ok(root, &["trace", "Open"]);
    write(root, "App/Panel.cs", &format!("{OPENER}\n// edited\n"));
    refreshed(root, &["trace", "Open"]).0
}

#[test]
fn a_static_constructor_of_another_type_stays_a_candidate() {
    let instance = "public Child() { this.Load(); }";
    let both = "static Child() { Warm(); } public Child() { this.Load(); }";
    for instance_side in [instance, both] {
        let out = check_competing_types(instance_side);
        let found: Vec<_> = out
            .lines()
            .filter(|l| l.contains("Demo.Panel.OnOpen\t") && l.contains("Demo.Child.Child"))
            .collect();
        for project in ["Quiet", "Built"] {
            assert!(
                found
                    .iter()
                    .any(|l| l.contains(&format!("[{project}/{project}.csproj] Demo.Child.Child"))),
                "{out}"
            );
        }
        assert!(found.iter().all(|l| l.contains("\tinferred\t")), "{out}");
    }
}

#[test]
fn runtime_text_stays_unknown_inside_nested_literals() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let procedures = "CREATE PROC dbo.Run @cols nvarchar(max) AS\n\
         EXEC(N'EXEC(N''UPDATE dbo.Shelf SET ' + @cols + N''')');\n\
         EXEC(N'EXEC(N''EXEC(N''''UPDATE dbo.Shelf SET ' + @cols + N''''')'')');\n\
         EXEC(N'EXEC sp_executesql N''UPDATE dbo.Shelf SET ' + @cols + N'''');\n\
         EXEC(N'DECLARE @s nvarchar(max) = N''UPDATE dbo.Shelf SET ' + @cols + N'''; EXEC(@s)');\n\
         EXEC(N'EXEC(N''' + @cols + N''')');\n";
    write(root, "Shelf.sql", SHELF);
    write(root, "Run.sql", procedures);
    let (out, err) = ok(root, &["impact", "dbo.Shelf"]);
    assert!(!out.contains("unread"), "{out}{err}");
    // Fixed text is still judged, beside runtime text or on its own.
    write(
        root,
        "Run.sql",
        "CREATE PROC dbo.Run @id nvarchar(max) AS\n\
         EXEC(N'EXEC(N''DELETE dbo.Shelf WHERE ('')');\n\
         EXEC(N'EXEC(N''SELECT FROM WHERE''); SELECT id FROM dbo.Shelf WHERE id = ' + @id);\n",
    );
    let (out, err) = refreshed(root, &["impact", "dbo.Shelf"]);
    assert!(out.contains("unread SQL parts 2"), "{out}{err}");
}
