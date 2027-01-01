use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use rusqlite::Connection;
use tempfile::tempdir;

const ORDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/order");

fn cli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dominomap"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

fn ok(root: &Path, args: &[&str]) -> String {
    let result = cli(root, args);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

fn failure(root: &Path, args: &[&str]) -> String {
    let result = cli(root, args);
    assert!(!result.status.success());
    String::from_utf8(result.stderr).unwrap()
}

#[test]
fn all_three_queries_share_one_index_and_only_find_accepts_substrings() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let run = |cmd: &str, term: &str| {
        ok(
            root,
            &[
                cmd,
                term,
                "--root",
                ORDER,
                "--db",
                "orders.sqlite3",
                "--details",
            ],
        )
    };
    let hits = run("find", "주문저장");
    assert!(
        hits.contains("주문 저장\tlabel\texact\t\tOrderForm.Designer.cs\t13"),
        "{hits}"
    );
    let db = root.join("orders.sqlite3");
    let before = fs::read(&db).unwrap();
    assert!(run("trace", "주 문저 장").contains("dbo.SaveOrder\tdbo.Orders"));
    assert!(run("impact", "Ord ers").contains("Shop.OrderForm.Save_Click\t주문 저장"));
    assert!(run("find", "SaveOrder").contains("dbo.SaveOrder\tprocedure\texact"));
    assert!(run("find", "Orders").contains("dbo.Orders\ttable\texact"));
    assert!(run("find", "저장").contains("주문 저장\tlabel\tpartial"));
    for (cmd, term) in [("trace", "저장"), ("impact", "Order")] {
        assert!(
            failure(
                root,
                &[cmd, term, "--root", ORDER, "--db", "orders.sqlite3"]
            )
            .contains("not found")
        );
    }
    assert_eq!(fs::read(db).unwrap(), before);
}

#[test]
fn exact_symbols_rank_before_partial_matches_and_documentation_never_creates_a_call() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let form = root.join("Panel.cs");
    let source = r#"class 배송보류 {
    void Wire() {
        this.extra.Caption = "배송 보류 해제";
        this.main.Text = "배송 보류";
        // 배송   보류 private_tail
        this.main.Click += Click;
    }
    void Click(){ var ignored = "/* 배송 보류 */"; }
}"#;
    fs::write(&form, format!("\u{feff}{source}")).unwrap();
    fs::write(root.join("Store.sql"),"/* header_tail 배송 보류 */\r\nCREATE PROC dbo.Detached AS\r\n-- 배송보류 body_tail\r\nSELECT '배송 보류';").unwrap();
    let report = ok(root, &["find", "배송보류", "--details"]);
    let hits: Vec<_> = report.lines().skip(2).collect();
    assert_eq!(hits.len(), 6, "{report}");
    assert!(hits[0].starts_with("배송 보류\tlabel\texact"));
    assert!(hits[1].starts_with("배송보류\tname\texact"));
    assert!(hits[2].starts_with("배송 보류 해제\tlabel\tpartial"));
    assert!(report.contains("배송   보류\tcomment\ttext only\t\tPanel.cs\t5"));
    assert!(report.contains("배송 보류\tprocedure header\ttext only\t\tStore.sql\t1"));
    assert!(!report.contains("_tail") && !report.contains("confirmed"));
    let trace = ok(root, &["trace", "배송보류", "--details"]);
    assert!(!trace.contains("Detached") && trace.contains("unresolved 1"));
    let bytes = fs::read(root.join("dominomap.sqlite3")).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("_tail"));
    fs::write(&form, source.replace("배송   보류", "발송 확인")).unwrap();
    assert!(ok(root, &["find", "발송확인", "--details"]).contains("발송 확인\tcomment"));
    fs::remove_file(form).unwrap();
    assert!(failure(root, &["find", "발송확인"]).contains("not found"));
    let db = Connection::open(root.join("dominomap.sqlite3")).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM files WHERE path='Panel.cs'",
            [],
            |r| r.get::<_, usize>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn lists_copies_and_keeps_project_and_deployment_evidence_separate() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    for folder in ["East", "West"] {
        let project = root.join(folder);
        fs::create_dir(&project).unwrap();
        fs::write(
            project.join("App.csproj"),
            r#"<Project Sdk="Microsoft.NET.Sdk"/>"#,
        )
        .unwrap();
        fs::write(
            project.join("Page.cs"),
            r#"class Page {
            void Init(){ this.btn.Text="작업 시작"; this.btn.Click+=Run; }
            void Run(){ this.started=true; }
        }"#,
        )
        .unwrap();
    }
    let list = root.join("deployment.tsv");
    fs::write(
        &list,
        "version\texecutable\tproject\nv3\tEast.exe\tEast/App.csproj\n",
    )
    .unwrap();
    assert!(ok(root, &["find", "작업시작"]).contains("2 locations"));
    let find = ok(
        root,
        &[
            "find",
            "작업시작",
            "--deployment",
            "deployment.tsv",
            "--details",
        ],
    );
    assert!(find.contains("[East/App.csproj] listed East.exe (v3, deployment row 2)"));
    assert!(find.contains("[West/App.csproj] unverified"));
    for folder in ["East", "West"] {
        assert!(find.contains(&format!("{folder}/App.csproj\t{folder}/Page.cs\t2")));
    }
    assert!(failure(root, &["trace", "작업시작"]).contains("ambiguous"));
    let path = ok(root, &["trace", "[East/App.csproj] 작업시작", "--details"]);
    let listed = ok(
        root,
        &[
            "trace",
            "[East/App.csproj] 작업시작",
            "--deployment",
            "deployment.tsv",
            "--details",
        ],
    );
    assert!(listed.contains("listed East.exe"));
    assert_eq!(
        path.split_once('\n').unwrap().1,
        listed.split_once('\n').unwrap().1
    );
    fs::write(root.join("omit.txt"), "West\n").unwrap();
    let only_east = cli(
        root,
        &["trace", "작업시작", "--exclude", "omit.txt", "--details"],
    );
    assert!(only_east.status.success());
    let output = String::from_utf8(only_east.stdout).unwrap();
    assert!(output.contains("excluded 1") && !output.contains("West"));
    assert!(
        String::from_utf8(only_east.stderr)
            .unwrap()
            .contains("exclusion list\tWest")
    );
    assert!(ok(root, &["find", "작업시작", "--details"]).contains("West/Page.cs"));
}

#[test]
fn exact_location_selects_only_one_button_or_table() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("App.csproj"),
        r#"<Project Sdk="Microsoft.NET.Sdk"/>"#,
    )
    .unwrap();
    for name in ["North", "South"] {
        fs::write(
            root.join(format!("{name}.cs")),
            format!(
                r#"class {name} {{
    void Setup() {{ this.save.Text="저장"; this.save.Click+=Run; }}
    void Run() {{ this.done=true; }}
}}"#
            ),
        )
        .unwrap();
        fs::write(root.join(format!("{name}.sql")),format!("CREATE TABLE {name}.Items(id int);\nGO\nCREATE PROC {name}.Load AS SELECT id FROM {name}.Items;")).unwrap();
    }
    assert!(failure(root, &["trace", "저장"]).contains("ambiguous"));
    let hits = ok(root, &["find", "저장", "--details"]);
    assert!(hits.contains("North.cs\t2") && hits.contains("South.cs\t2"));
    let selected = ok(root, &["trace", "저장", "--at", "South.cs:2"]);
    assert!(selected.contains("South.Run") && !selected.contains("North.Run"));
    assert!(failure(root, &["trace", "저장", "--at", "South.cs:3"]).contains("not found"));
    assert!(failure(root, &["impact", "Items"]).contains("ambiguous"));
    let selected = ok(root, &["impact", "Items", "--at", "North.sql:1"]);
    assert!(selected.contains("North.Load") && !selected.contains("South.Load"));
    assert!(failure(root, &["find", "저장", "--at", "South.cs:2"]).contains("--at"));
}

#[test]
fn loose_files_are_searchable_but_not_project_callers() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let app = root.join("App");
    fs::create_dir(&app).unwrap();
    fs::write(
        app.join("App.csproj"),
        r#"<Project><Compile Include="Live.cs"/></Project>"#,
    )
    .unwrap();
    for (path, label) in [
        ("App/Live.cs", "조회"),
        ("App/Archive.cs", "보관 조회"),
        ("Outside.cs", "외부 조회"),
    ] {
        fs::write(root.join(path),format!(r#"class Form {{ void Setup() {{ this.btn.Text="{label}"; this.btn.Click+=Go; }} void Go() {{ }} }}"#)).unwrap();
    }
    let hits = ok(root, &["find", "조회", "--details"]);
    assert!(hits.contains("App/App.csproj\tApp/Live.cs"), "{hits}");
    for path in ["App/Archive.cs", "Outside.cs"] {
        assert!(hits.contains(&format!("unverified\t{path}")), "{hits}");
    }
    assert!(failure(root, &["trace", "외부조회"]).contains("not found"));
    assert!(failure(root, &["trace", "보관조회"]).contains("not found"));
    assert!(ok(root, &["trace", "조회"]).contains("App/App.csproj"));
}

#[cfg(windows)]
#[test]
fn project_paths_preserve_spelling_but_resolve_different_case_on_windows() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("App.csproj"),r#"<Project><Compile Include="PAGE.CS"/><ProjectReference Include="LIBRARY.CSPROJ"/></Project>"#).unwrap();
    fs::write(
        root.join("Library.csproj"),
        r#"<Project><Compile Include="api.CS"/></Project>"#,
    )
    .unwrap();
    fs::write(root.join("Page.cs"),r#"class Page { Api api; void Init(){ this.go.Text="Run"; this.go.Click+=Click; } void Click(){ api.Open(); } }"#).unwrap();
    fs::write(
        root.join("Api.cs"),
        "public class Api { public void Open() {} }",
    )
    .unwrap();
    assert!(ok(root, &["find", "Run", "--details"]).contains("App.csproj\tPage.cs"));
    assert!(
        ok(root, &["trace", "Run", "--details"]).contains("[Library.csproj] Api.Open\tconfirmed")
    );
}

#[test]
fn multiline_labels_and_exclusion_reports_point_at_the_actual_source() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("Screen.cs"),
        r#"class Screen {
    void Setup() { this.save.Text =
        "저장 확인";
        this.save.Click += Absent;
    }
}"#,
    )
    .unwrap();
    let found = ok(root, &["find", "저장확인", "--details"]);
    assert!(found.contains("Screen.cs\t3"));
    let report = ok(
        root,
        &["trace", "저장확인", "--at", "Screen.cs:3", "--details"],
    );
    assert!(
        report.contains("missing definitions 1") && report.contains("Missing event handler Absent")
    );
    fs::write(root.join("exclude.txt"), "Screen.cs\n").unwrap();
    let diagnostic = failure(
        root,
        &["find", "저장확인", "--exclude", "exclude.txt", "--details"],
    );
    assert!(
        diagnostic.contains("excluded 1") && diagnostic.contains("exclusion list\tScreen.cs"),
        "{diagnostic}"
    );
}

#[test]
fn failed_scans_do_not_publish_partial_search_results() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("One.cs"), "class 업무 {}").unwrap();
    let original = ok(root, &["find", "업무", "--details"]);
    let db = root.join("dominomap.sqlite3");
    let saved = fs::read(&db).unwrap();
    fs::write(root.join("Bad.sql"), [0xff]).unwrap();
    fs::write(root.join("Invalid.cs"), "class Bad {").unwrap();
    let error = failure(root, &["find", "업무", "--details"]);
    assert!(
        error.contains("read failures 2")
            && error.contains("Bad.sql")
            && error.contains("Invalid.cs"),
        "{error}"
    );
    assert_eq!(fs::read(&db).unwrap(), saved);
    fs::write(root.join("omit.txt"), "Bad.sql\nInvalid.cs\n").unwrap();
    assert_eq!(
        ok(
            root,
            &["find", "업무", "--details", "--exclude", "omit.txt"]
        )
        .lines()
        .last(),
        original.lines().last()
    );
}
