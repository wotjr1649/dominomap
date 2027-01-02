//! A call reaches its method when C# lookup finds the type. Every source here
//! is invented.
use std::{fs, path::Path, process::Command};

use tempfile::{TempDir, tempdir};

fn run(root: &Path, db: &Path) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_dominomap"))
        .current_dir(root)
        .args(["trace", "Go", "--details", "--db"])
        .arg(db)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

// Refresh the kept index and check that a new one says the same.
fn trace(root: &Path) -> String {
    let kept = run(root, &root.join("dominomap.sqlite3"));
    let fresh = tempdir().unwrap();
    assert_eq!(kept, run(root, &fresh.path().join("fresh.sqlite3")));
    kept
}

fn write(root: &Path, name: &str, text: &str) {
    fs::write(root.join(name), text).unwrap();
}

fn sources(files: &[(&str, &str)]) -> TempDir {
    let dir = tempdir().unwrap();
    for (name, text) in files {
        write(dir.path(), name, text);
    }
    dir
}

// A form whose button runs `body`.
fn form(usings: &str, namespace: &str, members: &str, body: &str) -> String {
    format!(
        r#"{usings}
namespace {namespace} {{
    class OrderForm {{
        {members}
        void Init() {{ this.btn.Text = "Go"; this.btn.Click += Go_Click; }}
        void Go_Click(object sender, EventArgs e) {{ {body} }}
    }}
}}
"#
    )
}

// Every link from `from` to `to`, as confidences.
fn links<'a>(out: &'a str, from: &str, to: &str) -> Vec<&'a str> {
    out.lines()
        .filter_map(|line| {
            let mut columns = line.split('\t');
            (columns.next()? == from && columns.next()? == to).then_some(columns.next()?)
        })
        .collect()
}

fn unknown(out: &str, call: &str) -> bool {
    out.contains(&format!("Receiver type unknown for {call}"))
}

const STORE: &str = r#"namespace Acme.Data {
    class OrderStore {
        public OrderStore() { this.opened = true; }
        public void Save() { }
        public static void Clear() { }
    }
}
"#;

const FROM: &str = "Acme.Ui.OrderForm.Go_Click";
const SAVE: &str = "Acme.Data.OrderStore.Save";
const CLEAR: &str = "Acme.Data.OrderStore.Clear";
const CREATE: &str = "Acme.Data.OrderStore.OrderStore";

// The handler reaches `to` once for each of `count` written calls.
fn assert_confirmed(out: &str, to: &str, count: usize) {
    assert_eq!(links(out, FROM, to), vec!["confirmed"; count], "{out}");
}

#[test]
fn a_using_directive_names_the_type() {
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "OrderStore store;",
        "store.Save(); var local = new OrderStore(); local.Save();",
    );
    let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE)]);
    let out = trace(dir.path());
    assert_confirmed(&out, SAVE, 2);
    assert_confirmed(&out, CREATE, 1);
}

#[test]
fn an_enclosing_namespace_names_the_type() {
    let form = form(
        "",
        "Acme.Data.Forms.Orders",
        "OrderStore store;",
        "store.Save();",
    );
    let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE)]);
    let out = trace(dir.path());
    let from = "Acme.Data.Forms.Orders.OrderForm.Go_Click";
    assert_eq!(links(&out, from, SAVE), ["confirmed"], "{out}");
}

#[test]
fn an_alias_names_the_type_and_its_constructor() {
    let form = form(
        "using Db = Acme.Data.OrderStore;",
        "Acme.Ui",
        "Db store;",
        "store.Save(); var local = new Db(); local.Save(); Db.Clear();",
    );
    let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE)]);
    let out = trace(dir.path());
    assert_confirmed(&out, SAVE, 2);
    assert_confirmed(&out, CREATE, 1);
    assert_confirmed(&out, CLEAR, 1);
}

#[test]
fn a_dotted_name_starts_at_an_enclosing_namespace_or_at_global() {
    let form = form(
        "",
        "Acme.Ui",
        "Data.OrderStore near; global::Acme.Data.OrderStore far;",
        "near.Save(); far.Save(); var local = new Data.OrderStore();
         Data.OrderStore.Clear(); global::Acme.Data.OrderStore.Clear();",
    );
    let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE)]);
    let out = trace(dir.path());
    assert_confirmed(&out, SAVE, 2);
    assert_confirmed(&out, CREATE, 1);
    assert_confirmed(&out, CLEAR, 2);
}

#[test]
fn a_type_name_receives_its_static_method() {
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "",
        "OrderStore.Clear(); OrderStore.Save();",
    );
    let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE)]);
    let out = trace(dir.path());
    assert_confirmed(&out, CLEAR, 1);
    // An instance method is not reached through the type name.
    assert!(links(&out, FROM, SAVE).is_empty(), "{out}");
    assert!(unknown(&out, "OrderStore.Save"), "{out}");
}

#[test]
fn a_static_member_of_a_type_receives_the_call() {
    let services = r#"namespace Acme.Data {
        class Services {
            public static OrderStore Current { get; set; }
            public static readonly OrderStore Shared = new OrderStore();
            public OrderStore Mine { get; set; }
            private static OrderStore hidden;
            public static void Reset() { Services.hidden.Save(); }
        }
        class Derived : Services { }
    }
    "#;
    let calls = "Services.Current.Save(); Services.Shared.Save(); Derived.Current.Save();
        Services.Mine.Save(); Services.hidden.Save(); Services.Reset();";
    let dir = sources(&[
        ("Form.cs", &form("using Acme.Data;", "Acme.Ui", "", calls)),
        ("Store.cs", STORE),
        ("Services.cs", services),
    ]);
    // The second pass refreshes only the form, so the other classes are read
    // from what the index kept.
    for extra in ["", "Log();"] {
        let form = form(
            "using Acme.Data;",
            "Acme.Ui",
            "",
            &format!("{calls} {extra}"),
        );
        write(dir.path(), "Form.cs", &form);
        let out = trace(dir.path());
        assert_confirmed(&out, SAVE, 3);
        // Only a static member that the caller can see follows the type name.
        assert!(unknown(&out, "Services.Mine.Save"), "{out}");
        assert!(unknown(&out, "Services.hidden.Save"), "{out}");
        let own = links(&out, "Acme.Data.Services.Reset", SAVE);
        assert_eq!(own, ["confirmed"], "{out}");
    }
}

#[test]
fn a_property_types_its_receiver() {
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "private OrderStore Store { get; set; }",
        "Store.Save(); this.Store.Save();",
    );
    let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE)]);
    assert_confirmed(&trace(dir.path()), SAVE, 2);
}

#[test]
fn an_inherited_field_or_property_types_its_receiver() {
    // The base has its own directives, and the derived file has none.
    let base = r#"using Acme.Data;
    namespace Acme.Ui {
        class FormBase {
            protected OrderStore store;
            public OrderStore Store { get; set; }
            public static OrderStore Shared;
            private OrderStore secret;
        }
        class MiddleForm : FormBase { }
    }
    "#;
    let form = form(
        "",
        "Acme.Ui",
        "",
        "store.Save(); Store.Save(); this.store.Save(); base.Store.Save(); Shared.Save(); secret.Save();",
    )
    .replace("class OrderForm {", "class OrderForm : MiddleForm {");
    let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE), ("Base.cs", base)]);
    let out = trace(dir.path());
    assert_confirmed(&out, SAVE, 5);
    assert!(unknown(&out, "secret.Save"), "{out}");
}

#[test]
fn bases_and_constructors_are_looked_up() {
    let bases = r#"namespace Acme.Data {
        class SheetBase {
            public SheetBase(int id) { this.id = id; }
            protected void Print() { }
        }
        class Sheet : SheetBase { public Sheet() : base(1) { } }
    }
    "#;
    let form = r#"using Acme.Data;
    namespace Acme.Ui {
        class OrderForm : SheetBase {
            public OrderForm() : base(2) { }
            void Init() { this.btn.Text = "Go"; this.btn.Click += Go_Click; }
            void Go_Click(object sender, EventArgs e) { base.Print(); this.Print(); var f = new Make(); }
        }
        class Make { public Make() { var form = new OrderForm(); } }
    }
    "#;
    let dir = sources(&[("Form.cs", form), ("Base.cs", bases)]);
    let out = trace(dir.path());
    assert_confirmed(&out, "Acme.Data.SheetBase.Print", 2);
    let created = links(
        &out,
        "Acme.Ui.OrderForm.OrderForm",
        "Acme.Data.SheetBase.SheetBase",
    );
    assert_eq!(created, ["confirmed"], "{out}");
}

#[test]
fn a_contract_is_looked_up_on_both_sides() {
    let contract = r#"namespace Acme.Contracts {
        [ServiceContract]
        interface IOrders { [OperationContract] void Send(); }
    }
    "#;
    let server = r#"using Acme.Contracts;
    namespace Acme.Server {
        class OrderService : IOrders { public void Send() { } }
    }
    "#;
    let client = r#"using Acme.Contracts;
    namespace Acme.Client {
        class OrderClient : ClientBase<IOrders> { public void Send() { base.Channel.Send(); } }
    }
    "#;
    let form = form(
        "using Acme.Client;",
        "Acme.Ui",
        "OrderClient client;",
        "client.Send();",
    );
    let dir = sources(&[
        ("Form.cs", &form),
        ("Contract.cs", contract),
        ("Server.cs", server),
        ("Client.cs", client),
    ]);
    let out = trace(dir.path());
    let proxy = links(
        &out,
        "Acme.Client.OrderClient.Send",
        "Acme.Contracts.IOrders.Send",
    );
    assert_eq!(proxy, ["confirmed"], "{out}");
    let served = links(
        &out,
        "Acme.Contracts.IOrders.Send",
        "Acme.Server.OrderService.Send",
    );
    assert_eq!(served, ["confirmed"], "{out}");
}

#[test]
fn a_name_that_the_method_declares_is_not_a_type() {
    for declares in [
        "foreach (var OrderStore in items) OrderStore.Clear();",
        "try { } catch (Exception OrderStore) { OrderStore.Clear(); }",
        "using (var OrderStore = Open()) { OrderStore.Clear(); }",
        "if (item is Item OrderStore) OrderStore.Clear();",
        "switch (item) { case Item OrderStore: OrderStore.Clear(); break; }",
        "Find(out var OrderStore); OrderStore.Clear();",
        "items.ForEach(OrderStore => OrderStore.Clear());",
        "var (OrderStore, rest) = Split(); OrderStore.Clear();",
        "(var OrderStore, var rest) = Split(); OrderStore.Clear();",
        "var found = from OrderStore in items select OrderStore.Clear();",
    ] {
        let form = form("using Acme.Data;", "Acme.Ui", "", declares);
        let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE)]);
        let out = trace(dir.path());
        assert!(links(&out, FROM, CLEAR).is_empty(), "{declares}: {out}");
        assert!(unknown(&out, "OrderStore.Clear"), "{declares}: {out}");
    }
    // A declared type of that name is used, not the type that it hides.
    let local = "void Local(Item OrderStore) { OrderStore.Clear(); }";
    let form = form("using Acme.Data;", "Acme.Ui", "", local);
    let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE)]);
    let out = trace(dir.path());
    assert!(links(&out, FROM, CLEAR).is_empty(), "{out}");
    assert!(
        out.contains("No matching definition for Item.Clear"),
        "{out}"
    );
}

#[test]
fn a_member_or_nested_name_hides_a_type() {
    for members in [
        "object OrderStore;",
        "Item OrderStore { get; set; }",
        "event EventHandler OrderStore;",
        "void OrderStore() { }",
    ] {
        let form = form(
            "using Acme.Data;",
            "Acme.Ui",
            members,
            "OrderStore.Clear();",
        );
        let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE)]);
        let out = trace(dir.path());
        assert!(links(&out, FROM, CLEAR).is_empty(), "{members}: {out}");
    }
    // A nested type or type parameter wins over an imported type.
    let nested = form(
        "using Acme.Data;",
        "Acme.Ui",
        "class OrderStore { } OrderStore store;",
        "store.Save(); OrderStore.Clear();",
    );
    let base = "namespace Acme.Ui { class FormBase { protected class OrderStore { } } }";
    let derived = form(
        "using Acme.Data;",
        "Acme.Ui",
        "OrderStore store;",
        "store.Save();",
    )
    .replace("class OrderForm {", "class OrderForm : FormBase {");
    for form in [nested, derived] {
        let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE), ("Base.cs", base)]);
        let out = trace(dir.path());
        assert!(links(&out, FROM, SAVE).is_empty(), "{out}");
        assert!(links(&out, FROM, CLEAR).is_empty(), "{out}");
        assert!(
            out.contains("No matching definition for OrderStore.Save"),
            "{out}"
        );
    }
}

#[test]
fn an_unscanned_base_leaves_a_static_call_inferred() {
    let form = form("using Acme.Data;", "Acme.Ui", "", "OrderStore.Clear();")
        .replace("class OrderForm {", "class OrderForm : Form {");
    let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE)]);
    let out = trace(dir.path());
    assert_eq!(links(&out, FROM, CLEAR), ["inferred"], "{out}");
    assert!(
        out.contains("a base outside the sources may declare OrderStore"),
        "{out}"
    );
}

#[test]
fn an_alias_wins_over_an_outer_namespace() {
    let other = "namespace Acme.Other { class OrderStore { public void Save() { } } }";
    let form = form("", "Acme.Ui", "Data.OrderStore store;", "store.Save();").replace(
        "namespace Acme.Ui {",
        "namespace Acme.Ui { using Data = Acme.Other;",
    );
    let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE), ("Other.cs", other)]);
    let out = trace(dir.path());
    assert_confirmed(&out, "Acme.Other.OrderStore.Save", 1);
    assert!(links(&out, FROM, SAVE).is_empty(), "{out}");
}

#[test]
fn two_matching_types_stay_inferred() {
    let other = "namespace Acme.Other { class OrderStore {
        public void Save() { } public static void Clear() { } } }";
    let form = form(
        "using Acme.Data; using Acme.Other;",
        "Acme.Ui",
        "OrderStore store;",
        "store.Save(); OrderStore.Clear();",
    );
    let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE), ("Other.cs", other)]);
    let out = trace(dir.path());
    for to in [
        SAVE,
        CLEAR,
        "Acme.Other.OrderStore.Save",
        "Acme.Other.OrderStore.Clear",
    ] {
        assert_eq!(links(&out, FROM, to), ["inferred"], "{to}: {out}");
    }
}

#[test]
fn directives_apply_only_to_the_file_that_writes_them() {
    let designer = "using Acme.Data;
        namespace Acme.Ui { partial class OrderForm { OrderStore there; } }";
    let form = form(
        "",
        "Acme.Ui",
        "OrderStore here;",
        "here.Save(); there.Save();",
    )
    .replace("class OrderForm", "partial class OrderForm");
    let dir = sources(&[
        ("Form.cs", &form),
        ("Store.cs", STORE),
        ("Part.cs", designer),
    ]);
    let out = trace(dir.path());
    assert_confirmed(&out, SAVE, 1);
    assert!(
        out.contains("No matching definition for OrderStore.Save"),
        "{out}"
    );
}

#[test]
fn edits_to_what_lookup_reads_reach_untouched_callers() {
    let calls =
        "near.Save(); Services.Current.Save(); OrderStore.Clear(); held.Save(); Db.Clear();";
    let members = "Data.OrderStore near; OrderStore held;";
    let plain = form("", "Acme.Ui", members, calls);
    let dir = sources(&[("Form.cs", &plain), ("Store.cs", STORE)]);
    let root = dir.path();
    let out = trace(root);
    // Only the dotted name is found without a directive.
    assert_confirmed(&out, SAVE, 1);
    assert!(links(&out, FROM, CLEAR).is_empty(), "{out}");
    // Each step adds, removes or changes one thing that lookup reads. `trace`
    // compares the refreshed index with a new one.
    let services =
        |member: &str| format!("namespace Acme.Data {{ class Services {{ public {member} }} }}");
    let imports = form(
        "using Acme.Data; using Db = Acme.Data.OrderStore;",
        "Acme.Ui",
        members,
        calls,
    );
    for (name, text, reached) in [
        // A `using` and an alias appear in the caller.
        ("Form.cs", imports.clone(), 4),
        // A type with a static member appears elsewhere.
        (
            "Services.cs",
            services("static OrderStore Current { get; set; }"),
            5,
        ),
        (
            "Services.cs",
            "using Acme.Data; namespace Acme.Data { class Services {
            public static OrderStore Current; } }"
                .to_owned(),
            5,
        ),
        // The static modifier goes and returns.
        ("Services.cs", services("Acme.Data.OrderStore Current;"), 4),
        ("Services.cs", services("static OrderStore Current;"), 5),
        // The member's type changes.
        ("Services.cs", services("static int Current;"), 4),
        ("Services.cs", services("static OrderStore Current;"), 5),
        // A type in the caller's own namespace shadows the imported one.
        (
            "Near.cs",
            "namespace Acme.Ui { class OrderStore { } }".to_owned(),
            3,
        ),
        (
            "Near.cs",
            "namespace Acme.Ui { class Other { } }".to_owned(),
            5,
        ),
        // A nearer namespace takes over a dotted name without a type of its name.
        (
            "Near.cs",
            "namespace Acme.Ui.Data { class Unrelated { } }".to_owned(),
            4,
        ),
        (
            "Near.cs",
            "namespace Acme.Ui { class Other { } }".to_owned(),
            5,
        ),
        // The type is renamed and restored.
        (
            "Store.cs",
            STORE
                .replace("class OrderStore", "class Depot")
                .replace("public OrderStore()", "public Depot()"),
            0,
        ),
        ("Store.cs", STORE.to_owned(), 5),
        // The directives leave the caller again.
        ("Form.cs", plain.clone(), 1),
    ] {
        write(root, name, &text);
        let out = trace(root);
        let found = links(&out, FROM, SAVE).len() + links(&out, FROM, CLEAR).len();
        assert_eq!(found, reached, "{name}: {text}\n{out}");
    }
}

// The narrowed refresh of an unchanged method must judge again a call on a type
// whose file is gone. It once dropped the call.
#[test]
fn removing_a_type_file_keeps_the_calls_that_named_it() {
    let target =
        "namespace Acme.Ui; class Worker { public static void Run() { } public void Step() { } }";
    let caller = r#"namespace Acme.Ui {
        class Caller { Worker n; public static void Work() { n.Step(); Worker.Run(); } }
    }
    "#;
    let form = form("", "Acme.Ui", "", "Caller.Work();");
    // A call on an unknown receiver is reported while some method has its name.
    let other = "namespace Acme.Ui { class Other { public void Run() { } } }";
    let dir = sources(&[
        ("Form.cs", &form),
        ("Caller.cs", caller),
        ("Worker.cs", target),
        ("Other.cs", other),
    ]);
    let root = dir.path();
    let from = "Acme.Ui.Caller.Work";
    let out = trace(root);
    assert_eq!(
        links(&out, from, "Acme.Ui.Worker.Run"),
        ["confirmed"],
        "{out}"
    );
    fs::remove_file(root.join("Worker.cs")).unwrap();
    let out = trace(root);
    assert!(unknown(&out, "Worker.Run"), "{out}");
    assert!(
        out.contains("No matching definition for Worker.Step"),
        "{out}"
    );
}

#[test]
fn an_alias_reaches_a_static_member() {
    let services = "namespace Acme.Data { class Services { public static OrderStore Current; } }";
    let form = form(
        "using S = Acme.Data.Services; using D = Acme.Data;",
        "Acme.Ui",
        "",
        "S.Current.Save(); D.Services.Current.Save(); D::Services.Current.Save(); D::OrderStore.Clear();",
    );
    let dir = sources(&[
        ("Form.cs", &form),
        ("Store.cs", STORE),
        ("Services.cs", services),
    ]);
    let out = trace(dir.path());
    assert_confirmed(&out, SAVE, 3);
    assert_confirmed(&out, CLEAR, 1);
}

// A receiver that is only now typed once left these calls reported as unknown.
// A framework method on it must not make the line disappear.
#[test]
fn typing_a_receiver_does_not_drop_a_reported_call() {
    let other = "namespace Acme.Data { class Names {
        public void Select() { } public void Dispose() { }
        public override string ToString() { return null; } }
        class Limits { public const int Max = 1; }
        class FormBase { protected long total; } }";
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "private int Count { get; set; } private DataTable Rows { get; set; }
         private SqlDataAdapter Adapter { get; set; }",
        "Count.ToString(); Rows.Select(); Limits.Max.ToString(); total.ToString(); Adapter.Dispose();",
    )
    .replace("class OrderForm {", "class OrderForm : FormBase {");
    let dir = sources(&[("Form.cs", &form), ("Other.cs", other)]);
    let out = trace(dir.path());
    for call in [
        "Count.ToString",
        "Rows.Select",
        "Limits.Max.ToString",
        "total.ToString",
        "Adapter.Dispose",
    ] {
        assert!(out.contains(&format!("{call}()")), "{call}: {out}");
    }
}

// Folders with a project each, and the folders that each one references.
fn projects(root: &Path, projects: &[(&str, &[&str])]) {
    for (name, references) in projects {
        fs::create_dir_all(root.join(name)).unwrap();
        let items: String = references
            .iter()
            .map(|other| format!(r#"<ProjectReference Include="../{other}/{other}.csproj" />"#))
            .collect();
        let text = format!("<Project><ItemGroup>{items}</ItemGroup></Project>");
        write(root, &format!("{name}/{name}.csproj"), &text);
    }
}

// The label of a node that a project declares.
fn at(project: &str, name: &str) -> String {
    format!("[{project}/{project}.csproj] {name}")
}

// Every link of the handler in the Ui project to the node in \`project\`.
fn ui_links<'a>(out: &'a str, project: &str, name: &str) -> Vec<&'a str> {
    links(out, &at("Ui", FROM), &at(project, name))
}

// A form has controls, so a narrowed refresh needs the caller in a plain class.
#[test]
fn removing_a_type_of_the_same_name_keeps_the_calls_on_the_nearer_one() {
    let repo = |namespace: &str| {
        format!(
            "namespace {namespace} {{ public class Repo {{
                public static void Save() {{ }} public void Load() {{ }} }} }}"
        )
    };
    let keep = "namespace Lib { public class Keep { } }";
    let hub = "using Lib; namespace Acme.Ui { public class Hub {
        Repo r; public void Step() { Repo.Save(); r.Load(); } } }";
    let partial = hub.replace("class Hub", "partial class Hub");
    let form = form("", "Acme.Ui", "Hub hub;", "hub.Step();");
    let step = "Acme.Ui.Hub.Step";
    for hub in [hub, &partial] {
        let dir = sources(&[
            ("Form.cs", &form),
            ("Hub.cs", hub),
            ("LibRepo.cs", &repo("Lib")),
            ("Keep.cs", keep),
            ("UiRepo.cs", &repo("Acme.Ui")),
        ]);
        let check = || {
            let out = trace(dir.path());
            for name in ["Acme.Ui.Repo.Save", "Acme.Ui.Repo.Load"] {
                assert_eq!(links(&out, step, name), ["confirmed"], "{out}");
            }
        };
        check();
        fs::remove_file(dir.path().join("LibRepo.cs")).unwrap();
        check();
    }

    let dir = tempdir().unwrap();
    let root = dir.path();
    projects(root, &[("Core", &[]), ("Ui", &["Core"])]);
    write(root, "Ui/Form.cs", &form);
    write(root, "Ui/Hub.cs", hub);
    write(root, "Core/LibRepo.cs", &repo("Lib"));
    write(root, "Core/Keep.cs", keep);
    write(root, "Core/UiRepo.cs", &repo("Acme.Ui"));
    trace(root);
    fs::remove_file(root.join("Core/LibRepo.cs")).unwrap();
    let out = trace(root);
    for name in ["Acme.Ui.Repo.Save", "Acme.Ui.Repo.Load"] {
        let found = links(&out, &at("Ui", step), &at("Core", name));
        assert_eq!(found, ["confirmed"], "{out}");
    }
}

#[test]
fn a_reference_that_shows_a_namespace_reaches_untouched_callers() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let all: [(&str, &[&str]); 3] = [("Core", &[]), ("Other", &[]), ("Ui", &["Core", "Other"])];
    let less: [(&str, &[&str]); 3] = [("Core", &[]), ("Other", &[]), ("Ui", &["Core"])];
    projects(root, &all);
    write(
        root,
        "Core/Repo.cs",
        "namespace Lib { public class Repo { public static void Save() { } } }",
    );
    write(
        root,
        "Other/X.cs",
        "namespace Acme.Lib { public class X { } }",
    );
    write(
        root,
        "Ui/Form.cs",
        &form("", "Acme.Ui", "", "Lib.Repo.Save();"),
    );
    // \`Lib\` means \`Acme.Lib\` while that namespace is visible.
    let reached = |out: &str| ui_links(out, "Core", "Lib.Repo.Save").len();
    assert_eq!(reached(&trace(root)), 0);
    projects(root, &less);
    assert_eq!(reached(&trace(root)), 1);
    projects(root, &all);
    assert_eq!(reached(&trace(root)), 0);
}

#[test]
fn a_member_type_is_the_one_that_its_own_project_sees() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let blind: [(&str, &[&str]); 3] = [("Core", &[]), ("Other", &[]), ("Ui", &["Core", "Other"])];
    let sighted: [(&str, &[&str]); 3] = [
        ("Core", &["Other"]),
        ("Other", &[]),
        ("Ui", &["Core", "Other"]),
    ];
    projects(root, &blind);
    let repo = "namespace Lib { public class Repo { public static Lib.Other Shared; }
        public class Base { protected Lib.Other held; } }";
    let other = "namespace Lib { public class Other { public void Save() { } } }";
    let caller = form("", "Acme.Ui", "", "Lib.Repo.Shared.Save(); held.Save();")
        .replace("class OrderForm", "class OrderForm : Lib.Base");
    write(root, "Core/Repo.cs", repo);
    write(root, "Other/Other.cs", other);
    write(root, "Ui/Form.cs", &caller);
    let missing = |out: &str| {
        out.matches("No matching definition for Lib.Other.Save")
            .count()
    };
    let out = trace(root);
    assert_eq!(missing(&out), 2, "{out}");
    // An edit of the declaring file leaves the untouched caller as it was.
    write(root, "Core/Repo.cs", &format!("using System;\n{repo}"));
    let out = trace(root);
    assert_eq!(missing(&out), 2, "{out}");
    projects(root, &sighted);
    let out = trace(root);
    assert_eq!(
        ui_links(&out, "Other", "Lib.Other.Save"),
        ["confirmed"; 2],
        "{out}"
    );
    // The caller's own type of that name is not the member's type.
    write(root, "Ui/Own.cs", other);
    let out = trace(root);
    assert_eq!(
        ui_links(&out, "Other", "Lib.Other.Save"),
        ["confirmed"; 2],
        "{out}"
    );
    assert!(ui_links(&out, "Ui", "Lib.Other.Save").is_empty(), "{out}");
    write(root, "Core/Repo.cs", repo);
    trace(root);
}

#[test]
fn a_generic_type_of_the_same_name_keeps_its_own_members() {
    let calls = "Lib.Repo.Shared.Save();";
    let generic = "using Repo = Lib.Other;
        namespace Acme.Lib { public class Repo<T> {
            public static void Load() { } static Data.Other Shared;
            internal Repo Prop { get; set; } } }";
    let plain = "namespace Acme { namespace Lib { public class Repo {
        public void Load() { } public static global::Lib.Other Shared { get; set; } } } }";
    let near = "namespace Acme.Ui.Data { public class Repo { public static void Load() { } } }";
    let other = "namespace Lib { public class Other { public void Save() { } } }";
    let dir = sources(&[
        ("Form.cs", &form("", "Acme.Ui", "Data.Repo near;", calls)),
        ("Generic.cs", generic),
        ("Plain.cs", plain),
        ("Near.cs", near),
        ("Other.cs", other),
    ]);
    let out = trace(dir.path());
    assert_confirmed(&out, "Lib.Other.Save", 1);
    write(
        dir.path(),
        "Near.cs",
        &near.replace("class Repo", "class Repo<T>"),
    );
    let out = trace(dir.path());
    assert_confirmed(&out, "Lib.Other.Save", 1);
}

// Two declarations that are not partial are not valid C#. They share one type
// here, and a private member of one does not hide what the other shows.
#[test]
fn a_duplicate_declaration_refreshes_as_a_new_index_reads_it() {
    let lib = "namespace Lib { public class Repo { public static void Save() { } }
        public class Other { public void Save() { } } }";
    let hidden = "namespace Acme.Ui { public class Services { private static int Current; } }";
    let shown = "namespace Acme.Ui { static class Services { public static Lib.Other Current; } }";
    let caller = form(
        "using Lib;",
        "Acme.Ui",
        "",
        "Repo.Save(); Services.Current.Save();",
    );
    for (first, second) in [(hidden, shown), (shown, hidden)] {
        let dir = sources(&[
            ("Form.cs", &caller),
            ("Lib.cs", lib),
            ("S1.cs", first),
            ("S2.cs", second),
        ]);
        let out = trace(dir.path());
        assert_confirmed(&out, "Lib.Other.Save", 1);
        write(dir.path(), "Lib.cs", &format!("using System;\n{lib}"));
        let out = trace(dir.path());
        assert_confirmed(&out, "Lib.Other.Save", 1);
    }

    // Nor does an instance member give the type of a static one.
    let lib = "namespace Data { public class Other { public void Save() { } } }";
    let instance = "namespace Acme.Ui { public class Services { public Data.Other Current; } }";
    let shared = "namespace Acme.Ui { static class Services { public static Lib.Other Current; } }";
    let caller = form("", "Acme.Ui", "", "Services.Current.Save();");
    for (first, second) in [(instance, shared), (shared, instance)] {
        let dir = sources(&[
            ("Form.cs", &caller),
            ("Lib.cs", lib),
            ("S1.cs", first),
            ("S2.cs", second),
        ]);
        trace(dir.path());
        write(dir.path(), "Form.cs", &format!("using System;\n{caller}"));
        let out = trace(dir.path());
        assert!(links(&out, FROM, "Data.Other.Save").is_empty(), "{out}");
    }
}

#[test]
fn a_name_keeps_its_number_of_type_parameters() {
    let plain = "namespace Acme { public class Box {
        public Box() { this.Use(); } public static void Make() { } public void Use() { } } }";
    let generic = "namespace Acme.Ui { public partial class Box<T> {
        public Box() { this.Use(); } public static void Make() { } } }";
    let part = "namespace Acme.Ui { public partial class Box<T> { public void Use() { } } }";
    let derived = "namespace Acme.Ui { public class Crate : Box<int> {
        public void Fill() { this.Use(); } } }";
    let members = "Box plain; Box<int> typed; Crate crate;";
    let calls = "Box.Make(); Box<int>.Make(); plain.Use(); typed.Use(); crate.Fill();
        var a = new Box(); var b = new Acme.Ui.Box<int>();";
    let dir = sources(&[
        ("Form.cs", &form("", "Acme.Ui", members, calls)),
        ("Box.cs", plain),
        ("Generic.cs", generic),
        ("Part.cs", part),
        ("Crate.cs", derived),
    ]);
    let check = || {
        let out = trace(dir.path());
        for name in [
            "Acme.Box.Make",
            "Acme.Box.Use",
            "Acme.Box.Box",
            "Acme.Ui.Box<>.Make",
            "Acme.Ui.Box<>.Use",
            "Acme.Ui.Box<>.Box",
        ] {
            assert_confirmed(&out, name, 1);
        }
        let inherited = links(&out, "Acme.Ui.Crate.Fill", "Acme.Ui.Box<>.Use");
        assert_eq!(inherited, ["confirmed"], "{out}");
    };
    check();
    write(dir.path(), "Part.cs", &format!("using System;\n{part}"));
    check();
    write(dir.path(), "Box.cs", &format!("using System;\n{plain}"));
    check();

    // A generic construction alone has its constructor followed.
    let dir = sources(&[
        (
            "Form.cs",
            &form("", "Acme.Ui", "", "var b = new Acme.Ui.Box<int>();"),
        ),
        ("Generic.cs", generic),
        ("Part.cs", part),
    ]);
    let out = trace(dir.path());
    let used = links(&out, "Acme.Ui.Box<>.Box", "Acme.Ui.Box<>.Use");
    assert_eq!(used, ["confirmed"], "{out}");

    // The walk from a namespace passes a type of another arity.
    let lib = "namespace Lib { public class Box { public static void Make() { } } }";
    let own = "namespace App { public class Box<TKey, TValue> { public static void Make() { } } }";
    let dir = sources(&[
        (
            "Form.cs",
            &form(
                "using Lib;",
                "App",
                "",
                "Box.Make(); Box<int, long>.Make();",
            ),
        ),
        ("Lib.cs", lib),
        ("Own.cs", own),
    ]);
    let out = trace(dir.path());
    let from = "App.OrderForm.Go_Click";
    for name in ["Lib.Box.Make", "App.Box<,>.Make"] {
        assert_eq!(links(&out, from, name), ["confirmed"], "{out}");
    }
}

#[test]
fn a_method_is_reached_only_where_its_access_allows() {
    let repo = "namespace Acme.Data { public class Repo {
        public static void Save(object o) { } private static void Save(int id) { }
        protected static void Guard() { } static void Own() { }
        void Hidden() { } protected void Kept() { }
        public void Load() { this.Save(1); Repo.Own(); Hidden(); } } }";
    let child = "namespace Acme.Data { public class Child : Repo {
        public void Run() { Repo.Guard(); Kept(); base.Kept(); Repo.Own(); Hidden(); } } }";
    let calls = "Repo.Save(1); Repo.Guard(); Repo.Own(); r.Hidden(); r.Kept(); r.Load(); c.Run();";
    let form = form("using Acme.Data;", "Acme.Ui", "Repo r; Child c;", calls);
    let dir = sources(&[("Form.cs", &form), ("Repo.cs", repo), ("Child.cs", child)]);
    let check = || {
        let out = trace(dir.path());
        assert_confirmed(&out, "Acme.Data.Repo.Save(object)", 1);
        assert!(
            links(&out, FROM, "Acme.Data.Repo.Save(int)").is_empty(),
            "{out}"
        );
        for name in ["Guard", "Own", "Hidden", "Kept"] {
            let to = format!("Acme.Data.Repo.{name}");
            assert!(links(&out, FROM, &to).is_empty(), "{name}: {out}");
        }
        // Every call that no method answers stays reported.
        for call in ["Repo.Guard()", "Repo.Own()", "r.Hidden()", "r.Kept()"] {
            assert!(out.contains(call), "{call}: {out}");
        }
        // Its own type reaches every method, a derived one the protected ones.
        let load = "Acme.Data.Repo.Load";
        for name in ["Save(int)", "Own", "Hidden"] {
            let to = format!("Acme.Data.Repo.{name}");
            assert_eq!(links(&out, load, &to), ["confirmed"], "{name}: {out}");
        }
        let run = "Acme.Data.Child.Run";
        assert_eq!(
            links(&out, run, "Acme.Data.Repo.Guard"),
            ["confirmed"],
            "{out}"
        );
        assert_eq!(
            links(&out, run, "Acme.Data.Repo.Kept"),
            ["confirmed"; 2],
            "{out}"
        );
        for name in ["Own", "Hidden"] {
            let to = format!("Acme.Data.Repo.{name}");
            assert!(links(&out, run, &to).is_empty(), "{name}: {out}");
        }
    };
    check();
    write(dir.path(), "Form.cs", &format!("{form}// edited\n"));
    check();
    // A change of access alone reaches the callers.
    write(
        dir.path(),
        "Repo.cs",
        &repo.replace("static void Own", "public static void Own"),
    );
    let out = trace(dir.path());
    assert_confirmed(&out, "Acme.Data.Repo.Own", 1);
    write(dir.path(), "Repo.cs", repo);
    check();

    // A construction that access keeps away stays reported.
    let shut = "namespace Acme.Data { public class Shut {
        static Shut() { Repo.Save(null); } Shut() { Repo.Save(null); } } }";
    let calls = "new Shut();";
    let caller = format!(
        "using Acme.Data;\nusing System;\n{}",
        self::form("", "Acme.Ui", "", calls)
    );
    write(dir.path(), "Shut.cs", shut);
    write(dir.path(), "Form.cs", &caller);
    let out = trace(dir.path());
    assert!(
        links(&out, FROM, "Acme.Data.Shut.Shut()").is_empty(),
        "{out}"
    );
    assert!(
        out.contains("No matching definition for Shut.Shut"),
        "{out}"
    );
    let run = links(&out, FROM, "Acme.Data.Shut.Shut() static");
    assert_eq!(run, ["inferred"], "{out}");
}

#[test]
fn a_primary_constructor_parameter_hides_a_type() {
    let lib = "namespace Acme.Data {
        public class Repo { public static void Save() { } }
        public class Other { public void Save() { } }
        public class FormBase { protected Other held; public FormBase(Other o) { } } }";
    let calls = "Repo.Save(); Again(); held.Save();";
    let form = form("using Acme.Data;", "Acme.Ui", "", calls).replace(
        "class OrderForm",
        "partial class OrderForm(Other Repo) : FormBase(Repo)",
    );
    let part = "namespace Acme.Ui { partial class OrderForm { void Again() { Repo.Save(); } } }";
    let dir = sources(&[("Form.cs", &form), ("Lib.cs", lib), ("Part.cs", part)]);
    let check = || {
        let out = trace(dir.path());
        assert!(!out.contains("Acme.Data.Repo.Save"), "{out}");
        assert_confirmed(&out, "Acme.Data.Other.Save", 2);
        let again = links(&out, "Acme.Ui.OrderForm.Again", "Acme.Data.Other.Save");
        assert_eq!(again, ["confirmed"], "{out}");
    };
    check();
    write(dir.path(), "Part.cs", &format!("using System;\n{part}"));
    check();
}

#[test]
fn an_internal_type_of_another_project_is_not_visible() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    projects(root, &[("Data", &[]), ("Ui", &["Data"])]);
    let hidden = "namespace Acme.Ui { class Repo {
        public static void Save() { } public void Load() { } } }";
    let outer = "namespace Acme { public class Repo {
        public static void Save() { } public void Load() { } } }";
    write(root, "Data/Repo.cs", hidden);
    write(root, "Ui/Repo.cs", outer);
    let kit =
        "namespace Acme.Ui { class Kit { public Kit() { Kit.Warm(); } static void Warm() { } }
        class Lamp { static Lamp() { Warm(); } static void Warm() { } } }";
    write(root, "Data/Kit.cs", kit);
    write(
        root,
        "Ui/Form.cs",
        &form(
            "",
            "Acme.Ui",
            "Repo r;",
            "Repo.Save(); r.Load(); new Kit(); new Lamp();",
        ),
    );
    let check = |near: &[&str], far: &[&str]| {
        let out = trace(root);
        for name in ["Save", "Load"] {
            let found = ui_links(&out, "Data", &format!("Acme.Ui.Repo.{name}"));
            assert_eq!(found, near, "{name}: {out}");
            let found = ui_links(&out, "Ui", &format!("Acme.Repo.{name}"));
            assert_eq!(found, far, "{name}: {out}");
        }
    };
    check(&[], &["confirmed"]);
    // Nothing else answers this construction, so it stays reported.
    let out = trace(root);
    assert!(
        ui_links(&out, "Data", "Acme.Ui.Kit.Kit").is_empty(),
        "{out}"
    );
    assert!(out.contains("No matching definition for Kit.Kit"), "{out}");
    assert!(
        out.contains("No matching definition for Lamp.Lamp"),
        "{out}"
    );
    // A friend declaration makes the choice uncertain.
    let friend = "[assembly: System.Runtime.CompilerServices.InternalsVisibleTo(\"Ui\")]\n";
    write(root, "Data/Friends.cs", friend);
    check(&["inferred"], &[]);
    fs::remove_file(root.join("Data/Friends.cs")).unwrap();
    check(&[], &["confirmed"]);
    write(
        root,
        "Data/Friends.cs",
        &format!("#if DEBUG\n{friend}#endif\n"),
    );
    check(&["inferred"], &[]);
    fs::remove_file(root.join("Data/Friends.cs")).unwrap();
    let project =
        r#"<Project><ItemGroup><InternalsVisibleTo Include="Ui" /></ItemGroup></Project>"#;
    write(root, "Data/Data.csproj", project);
    check(&["inferred"], &[]);
    write(root, "Data/Data.csproj", "<Project/>");
    check(&[], &["confirmed"]);
    write(
        root,
        "Data/Repo.cs",
        &hidden.replace("class Repo", "public class Repo"),
    );
    check(&["confirmed"], &[]);
    write(root, "Data/Repo.cs", hidden);
    check(&[], &["confirmed"]);
}

// A directive of another part does not make a hidden type the one that a
// construction means.
#[test]
fn a_hidden_constructor_is_judged_by_the_directives_of_its_own_file() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    projects(root, &[("Data", &[]), ("Ui", &["Data"])]);
    let kit = "namespace Lib { class Kit { public Kit() { Kit.Warm(); } static void Warm() { } } }";
    write(root, "Data/Kit.cs", kit);
    // `Kit` is a type outside the sources here.
    let form = form("using Ext;", "Acme.Ui", "", "new Kit(); Fill();")
        .replace("class OrderForm", "partial class OrderForm");
    write(root, "Ui/Form.cs", &form);
    let part = "using Lib; namespace Acme.Ui { partial class OrderForm { void Fill() { } } }";
    write(root, "Ui/Part.cs", part);
    let reported = |count: usize| {
        let out = trace(root);
        let found = out.matches("No matching definition for Kit.Kit").count();
        assert_eq!(found, count, "{out}");
    };
    reported(0);
    write(
        root,
        "Ui/Form.cs",
        &form.replace("Fill();", "Fill(); Fill();"),
    );
    reported(0);
    // In the part that writes the directive, it is the hidden type.
    write(root, "Ui/Part.cs", &part.replace("{ }", "{ new Kit(); }"));
    reported(1);
    write(
        root,
        "Data/Kit.cs",
        &kit.replace("Kit.Warm();", "Kit.Warm(); Kit.Warm();"),
    );
    reported(1);
}

// A base that is not scanned may declare a member that wins over a type name.
// An interface cannot, and a namespace is not taken for a member.
#[test]
fn a_static_call_stays_confirmed_unless_an_unscanned_base_class_could_win() {
    let lib = "namespace Acme.Data {
        public class Repo { public static void Save() { } }
        public class Services { public static Repo Current; public void Use() { } }
        public class Plain { } public class Screen : Form { } public interface INear { } }";
    let to = "Acme.Data.Repo.Save";
    let cases = [
        ("", "inferred", "Form"),
        ("", "inferred", "System.Windows.Forms.UserControl"),
        ("", "inferred", "XtraForm, IDisposable"),
        ("", "confirmed", "IDisposable"),
        (
            "",
            "confirmed",
            "System.ComponentModel.INotifyPropertyChanged, IDisposable",
        ),
        ("", "confirmed", "Plain, IDisposable"),
        ("", "confirmed", "INear"),
        ("", "inferred", "Screen"),
        // The first letters alone do not make an interface.
        ("", "inferred", "Inventory"),
    ];
    for (usings, confidence, bases) in cases {
        let form = form(
            &format!("using Acme.Data; {usings}"),
            "Acme.Ui",
            "",
            "Repo.Save(); Services.Current.ToString();",
        )
        .replace("class OrderForm", &format!("class OrderForm : {bases}"));
        let dir = sources(&[("Form.cs", &form), ("Lib.cs", lib)]);
        let out = trace(dir.path());
        assert_eq!(links(&out, FROM, to), [confidence], "{bases}: {out}");
    }
    let calls = "Acme.Data.Repo.Save(); D.Repo.Save(); D::Repo.Save();
        Acme.Data.Services.Current.Use(); R.Save(); Services.Current.Use();";
    let form = form(
        "using Acme.Data; using D = Acme.Data; using R = Acme.Data.Repo;",
        "Acme.Ui",
        "",
        calls,
    )
    .replace("class OrderForm", "partial class OrderForm : IDisposable");
    let part = "namespace Acme.Ui { partial class OrderForm : Form { } }";
    let repo = "Acme.Data.Repo.Save";
    let lib = lib.replace(
        "public static Repo Current;",
        "public static Services Current;",
    );
    let dir = sources(&[("Form.cs", &form), ("Lib.cs", &lib), ("Part.cs", part)]);
    let out = trace(dir.path());
    let found = links(&out, FROM, repo);
    let count = |confidence| found.iter().filter(|c| **c == confidence).count();
    assert_eq!((count("confirmed"), count("inferred")), (3, 1), "{out}");
    let mut used = links(&out, FROM, "Acme.Data.Services.Use");
    used.sort_unstable();
    assert_eq!(used, ["confirmed", "inferred"], "{out}");
}

// The commas of a tuple, an array rank or a comment separate no type arguments.
#[test]
fn only_a_comma_between_type_arguments_adds_a_type_parameter() {
    let lib = "namespace Acme.Data {
        public class Audit { public static void Write() { } }
        public class Other { public void Save() { } }
        public class Helper { public Helper() { Audit.Write(); } }
        public class Base<T> { public Base() { Audit.Write(); } protected void Load() { }
            protected Other Kept; }
        public class Quiet<T> { public Quiet() { new Helper(); } }
        public class Box<T> { public static void Make() { } public void Use() { } }
        public class Box<T, U> { public static void Make() { } } }";
    let derived = "using Acme.Data; namespace Acme.Ui {
        public class Tupled : Base<(int, int)> { public Tupled() { }
            public void Fill() { Load(); Kept.Save(); } }
        public class Gridded : Base<int[,]> { public Gridded() { }
            public void Fill() { Load(); Kept.Save(); } }
        public class Noted : Base<int /* key, value */> { public Noted() { } }
        public class Lined : Base<int // key, value
            > { public Lined() { } }
        public class TupledQuiet : Quiet<(int, int)> { public TupledQuiet() { } }
        public class GriddedQuiet : Quiet<int[,]> { public GriddedQuiet() { } } }";
    let members = "Box<(int, string)> tupled; Box<int[,]> gridded;
        Box<int /* > , < */> noted; Box<System.Tuple<int, (int, int)[]>> nested;";
    let calls = "new Tupled().Fill(); new Gridded().Fill(); new Noted(); new Lined();
        new TupledQuiet(); new GriddedQuiet();
        tupled.Use(); gridded.Use(); noted.Use(); nested.Use();
        Box<(int, string)>.Make(); Box<int[,]>.Make(); Wide.Make();";
    let usings = "using Acme.Data; using Wide = Acme.Data.Box<(int, int)>;";
    let dir = sources(&[
        ("Form.cs", &form(usings, "Acme.Ui", members, calls)),
        ("Lib.cs", lib),
        ("Derived.cs", derived),
    ]);
    let out = trace(dir.path());
    assert_confirmed(&out, "Acme.Data.Box<>.Use", 4);
    assert_confirmed(&out, "Acme.Data.Box<>.Make", 3);
    assert_confirmed(&out, "Acme.Data.Box<,>.Make", 0);
    let confirmed = |from: &str, to: &str| {
        let found = links(&out, &format!("Acme.{from}"), &format!("Acme.Data.{to}"));
        assert_eq!(found, ["confirmed"], "{from} -> {to}: {out}");
    };
    for derived in ["Tupled", "Gridded", "Noted", "Lined"] {
        confirmed(&format!("Ui.{derived}.{derived}"), "Base<>.Base");
    }
    for derived in ["TupledQuiet", "GriddedQuiet"] {
        confirmed(&format!("Ui.{derived}.{derived}"), "Quiet<>.Quiet");
    }
    for derived in ["Tupled", "Gridded"] {
        confirmed(&format!("Ui.{derived}.Fill"), "Base<>.Load");
        confirmed(&format!("Ui.{derived}.Fill"), "Other.Save");
    }
}

// A `file` type means nothing outside its file, where C# reads on.
#[test]
fn a_file_type_is_seen_only_in_its_own_file() {
    let local = "namespace Acme.Ui {
        file class Repo { public static void Save() { } public void Use() { } }
        public class Near { public void Fill() { Repo.Save(); new Repo().Use(); } } }";
    let shared = "namespace Acme.Ui {
        file class Settings { public static Lib.Other Current; } }";
    let lib = "namespace Lib {
        public class Repo { public static void Save() { } public void Use() { } }
        public class Other { public void Save() { } }
        public class Third { public void Save() { } }
        public class Settings { public static Third Current; } }";
    let form = |usings| {
        form(
            usings,
            "Acme.Ui",
            "Repo kept;",
            "Repo.Save(); kept.Use(); new Repo().Use(); new Near().Fill();
             Settings.Current.Save();",
        )
    };
    let dir = sources(&[
        ("Form.cs", &form("using Lib;")),
        ("Local.cs", local),
        ("Shared.cs", shared),
        ("Lib.cs", lib),
    ]);
    let near = "Acme.Ui.Near.Fill";
    let check = |open: bool| {
        let out = trace(dir.path());
        let (seen, hidden) = if open {
            ("Acme.Ui", "Lib")
        } else {
            ("Lib", "Acme.Ui")
        };
        assert_confirmed(&out, &format!("{seen}.Repo.Save"), 1);
        assert_confirmed(&out, &format!("{seen}.Repo.Use"), 2);
        assert_confirmed(&out, &format!("{hidden}.Repo.Save"), 0);
        assert_confirmed(&out, &format!("{hidden}.Repo.Use"), 0);
        let member = if open { "Lib.Other" } else { "Lib.Third" };
        assert_confirmed(&out, &format!("{member}.Save"), 1);
        for name in ["Acme.Ui.Repo.Save", "Acme.Ui.Repo.Use"] {
            assert_eq!(links(&out, near, name), ["confirmed"], "{out}");
        }
    };
    check(false);
    write(dir.path(), "Local.cs", &local.replace("file ", ""));
    write(dir.path(), "Shared.cs", &shared.replace("file ", "public "));
    check(true);
    write(dir.path(), "Local.cs", local);
    write(dir.path(), "Shared.cs", shared);
    check(false);
    // A body edit of the declaring file leaves the others as they are.
    let more = local.replace("Repo.Save(); new", "Repo.Save(); Repo.Save(); new");
    write(dir.path(), "Local.cs", &more);
    let out = trace(dir.path());
    let twice = ["confirmed", "confirmed"];
    assert_eq!(links(&out, near, "Acme.Ui.Repo.Save"), twice, "{out}");

    // Without another type of that name, nothing outside the file is linked.
    write(dir.path(), "Form.cs", &form(""));
    let out = trace(dir.path());
    for name in ["Acme.Ui.Repo.Save", "Acme.Ui.Repo.Use", "Lib.Repo.Save"] {
        assert_confirmed(&out, name, 0);
        assert!(links(&out, FROM, name).is_empty(), "{out}");
    }
}

#[test]
fn a_type_parameter_hides_a_type_only_where_it_is_declared() {
    let lib = "namespace Lib {
        public class OrderStore { public static void Clear() { } public void Save() { } }
        public class Repo { public static void Clear() { } public void Save() { } }
        public class Shape<Repo> { public void Keep<OrderStore>() { } } }";
    let members = "OrderStore store;
        void Helper<OrderStore>() { }
        void Own<OrderStore>(OrderStore item) {
            item.Save(); OrderStore kept = item; kept.Save(); OrderStore.Clear(); }
        void Local() { void Inner<Repo>(Repo r) { r.Save(); } Repo.Clear(); }";
    let derived = "using Lib; namespace Acme.Ui {
        public class Derived : Shape<int> {
            public void Fill() { Repo.Clear(); OrderStore.Clear(); } } }";
    let calls = "OrderStore.Clear(); store.Save(); Own(1); Local(); new Derived().Fill();";
    let text = form("using Lib;", "Acme.Ui", members, calls);
    let dir = sources(&[("Form.cs", &text), ("Lib.cs", lib), ("Derived.cs", derived)]);
    let own = "Acme.Ui.OrderForm.Own";
    let check = |generic: bool| {
        let out = trace(dir.path());
        assert_confirmed(&out, "Lib.OrderStore.Clear", 1);
        assert_confirmed(&out, "Lib.OrderStore.Save", 1);
        for to in ["Lib.OrderStore.Clear", "Lib.Repo.Clear"] {
            let found = links(&out, "Acme.Ui.Derived.Fill", to);
            assert_eq!(found, ["confirmed"], "{to}: {out}");
        }
        let local = "Acme.Ui.OrderForm.Local";
        assert_eq!(links(&out, local, "Lib.Repo.Clear"), ["confirmed"], "{out}");
        assert!(links(&out, local, "Lib.Repo.Save").is_empty(), "{out}");
        let saves = if generic { 0 } else { 2 };
        let found = links(&out, own, "Lib.OrderStore.Save");
        assert_eq!(found, vec!["confirmed"; saves], "{out}");
        let found = links(&out, own, "Lib.OrderStore.Clear");
        assert_eq!(found.len(), usize::from(!generic), "{out}");
    };
    check(true);
    write(
        dir.path(),
        "Form.cs",
        &text.replace("Own<OrderStore>", "Own"),
    );
    check(false);
    write(dir.path(), "Form.cs", &text);
    check(true);
    // A nested type of a base does hide the name in a derived class.
    let nested = lib.replace("public void Keep", "public class Repo { } public void Keep");
    write(dir.path(), "Lib.cs", &nested);
    let out = trace(dir.path());
    let found = links(&out, "Acme.Ui.Derived.Fill", "Lib.Repo.Clear");
    assert!(found.is_empty(), "{out}");
}

#[test]
fn a_class_takes_members_only_from_its_base_class() {
    let lib = "namespace Lib { public static class Repo { public static void Clear() { } } }";
    let shape = "namespace Acme.Ui {
        public class Cache { public void Clear() { } }
        public class Shape { protected Cache Repo; } }";
    let types = "using Lib; namespace Acme.Ui {
        public interface IHasRepo { Cache Repo { get; } }
        public interface IMore : IHasRepo { public void Both() { Repo.Clear(); } }
        public interface Holder { class Repo { } }
        public interface IPing { public void Ping() { } protected static void Poke() { } }
        public class Held : IHasRepo {
            Cache IHasRepo.Repo => null;
            public void Fill() { Repo.Clear(); } }
        public class Named : Holder { public void Fill() { Repo.Clear(); } }
        public class Pinged : IPing { public void Fill() { this.Ping(); IPing.Poke(); } }
        public class Shaped : Shape { public void Fill() { Repo.Clear(); } } }";
    let calls = "new Held().Fill(); new Named().Fill(); new Pinged().Fill();
        new Shaped().Fill(); IMore more; more.Both();";
    let text = form("", "Acme.Ui", "", calls);
    let dir = sources(&[
        ("Form.cs", &text),
        ("Lib.cs", lib),
        ("Shape.cs", shape),
        ("Types.cs", types),
    ]);
    let imported = "Lib.Repo.Clear";
    let member = "Acme.Ui.Cache.Clear";
    let check = |class: bool| {
        let out = trace(dir.path());
        let shaped = if class { member } else { imported };
        let expected = [
            ("Held.Fill", imported),
            ("Named.Fill", imported),
            ("Shaped.Fill", shaped),
            ("IMore.Both", member),
        ];
        for (from, to) in expected {
            let from = format!("Acme.Ui.{from}");
            assert_eq!(links(&out, &from, to), ["confirmed"], "{from}: {out}");
            let other = if to == member { imported } else { member };
            assert!(links(&out, &from, other).is_empty(), "{from}: {out}");
        }
        for to in ["Acme.Ui.IPing.Ping", "Acme.Ui.IPing.Poke"] {
            let found = links(&out, "Acme.Ui.Pinged.Fill", to);
            assert!(found.is_empty(), "{to}: {out}");
        }
    };
    check(true);
    // The base class becomes an interface, which gives a class no member.
    let interface = shape.replace(
        "public class Shape { protected Cache Repo; }",
        "public interface Shape { Cache Repo { get; } }",
    );
    write(dir.path(), "Shape.cs", &interface);
    check(false);
    write(dir.path(), "Shape.cs", shape);
    check(true);
}

#[test]
fn a_file_type_is_its_own_type() {
    let lib = "namespace Lib {
        public class First { public void Save() { } }
        public class Second { public void Save() { } }
        public class Third { public void Save() { } } }";
    let filed = |store: &str, user: &str| {
        format!(
            "namespace Acme.Ui {{
            file class Services {{
                public static Lib.{store} Store;
                public Services() {{ }}
                public void Run() {{ Store.Save(); this.Lost(); }} }}
            public class {user} {{
                public void Fill() {{ Services.Store.Save(); new Services().Run(); }} }} }}"
        )
    };
    let plain = "namespace Acme.Ui {
        public class Services {
            public static Lib.Third Store;
            public static void Clear() { }
            public void Run() { } }
        public class Third {
            public void Fill() { Services.Store.Save(); new Services().Run(); Services.Clear(); } } }";
    let record = "namespace Acme.Ui {
        file record Services { public static void Clear() { } }
        public class Fourth { public void Fill() { Services.Clear(); } } }";
    let calls = "new First().Fill(); new Second().Fill(); new Third().Fill(); new Fourth().Fill();";
    let text = form("", "Acme.Ui", "", calls);
    let first = filed("First", "First");
    let dir = sources(&[
        ("Form.cs", &text),
        ("Lib.cs", lib),
        ("First.cs", &first),
        ("Second.cs", &filed("Second", "Second")),
        ("Plain.cs", plain),
        ("Record.cs", record),
    ]);
    let check = || {
        let out = trace(dir.path());
        for name in ["First", "Second", "Third"] {
            let from = format!("Acme.Ui.{name}.Fill");
            for store in ["First", "Second", "Third"] {
                let found = links(&out, &from, &format!("Lib.{store}.Save"));
                let expected = usize::from(name == store);
                assert_eq!(found, vec!["confirmed"; expected], "{from} {store}: {out}");
            }
            let found = links(&out, &from, "Acme.Ui.Services.Run");
            assert_eq!(found, ["confirmed"], "{from}: {out}");
        }
        // Each `Run` of a `file` type writes to its own store.
        for store in ["First", "Second"] {
            let found = links(&out, "Acme.Ui.Services.Run", &format!("Lib.{store}.Save"));
            assert_eq!(found, ["confirmed"], "{store}: {out}");
        }
        let clear = "Acme.Ui.Services.Clear";
        assert_eq!(
            links(&out, "Acme.Ui.Third.Fill", clear),
            ["confirmed"],
            "{out}"
        );
        assert!(
            links(&out, "Acme.Ui.Fourth.Fill", clear).is_empty(),
            "{out}"
        );
        assert!(
            !out.contains("No matching definition for Services.Services"),
            "{out}"
        );
        // Reports name a `file` type as the sources do.
        let lost = "No matching definition for Acme.Ui.Services.Lost";
        assert!(out.contains(lost), "{out}");
        assert!(!out.contains("Services#"), "{out}");
    };
    check();
    // A body edit, then the `file` type moves to another file.
    let more = first.replace(
        "new Services().Run();",
        "new Services().Run(); this.Fill();",
    );
    write(dir.path(), "First.cs", &more);
    check();
    fs::remove_file(dir.path().join("First.cs")).unwrap();
    write(dir.path(), "Moved.cs", &first);
    check();
}

#[test]
fn each_part_of_one_file_keeps_its_own_directives() {
    let data = "namespace Data.First { public class Repo { public static void Clear() { } } }
        namespace Data.Second { public class Repo { public static void Clear() { } } }";
    let form = r#"
namespace Acme.Ui {
    using Repo = Data.First.Repo;
    partial class OrderForm {
        void Init() { this.btn.Text = "Go"; this.btn.Click += Go_Click; }
        void Go_Click(object sender, EventArgs e) { Repo.Clear(); this.Other(); }
    }
}
namespace Acme.Ui {
    using Repo = Data.Second.Repo;
    partial class OrderForm {
        Repo store;
        void Other() { Repo.Clear(); }
    }
}
"#;
    let dir = sources(&[("Form.cs", form), ("Data.cs", data)]);
    let check = |second: &str| {
        let out = trace(dir.path());
        let first = "Data.First.Repo.Clear";
        assert_eq!(links(&out, FROM, first), ["confirmed"], "{out}");
        let other = "Acme.Ui.OrderForm.Other";
        assert_eq!(links(&out, other, second), ["confirmed"], "{out}");
        assert_eq!(
            links(&out, other, first).len(),
            usize::from(second == first),
            "{out}"
        );
    };
    check("Data.Second.Repo.Clear");
    let same = form.replace(
        "using Repo = Data.Second.Repo;",
        "using Repo = Data.First.Repo;",
    );
    write(dir.path(), "Form.cs", &same);
    check("Data.First.Repo.Clear");
    write(dir.path(), "Form.cs", form);
    check("Data.Second.Repo.Clear");
}

#[test]
fn own_project_first_applies_only_to_one_full_name() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    projects(root, &[("App", &["Lib"]), ("Lib", &[])]);
    let repo = |namespace: &str| {
        format!(
            "namespace {namespace} {{ public class Repo {{
                public static void Clear() {{ }} public void Save() {{ }} }} }}"
        )
    };
    write(root, "App/Near.cs", &repo("Acme.Near"));
    write(root, "Lib/Far.cs", &repo("Acme.Far"));
    let form = form(
        "using Acme.Near; using Acme.Far;",
        "Acme.Ui",
        "Repo store;",
        "store.Save(); Repo.Clear();",
    );
    write(root, "App/Form.cs", &form);
    let out = trace(root);
    let from = at("App", FROM);
    for member in ["Save", "Clear"] {
        for to in [
            at("App", &format!("Acme.Near.Repo.{member}")),
            at("Lib", &format!("Acme.Far.Repo.{member}")),
        ] {
            assert_eq!(links(&out, &from, &to), ["inferred"], "{to}: {out}");
        }
    }
}

#[test]
fn a_name_hides_a_type_only_in_its_own_scope() {
    let data = "namespace Data { public class Repo { public static void Clear() { } } }";
    // Each body compiles, and its last call names the type.
    let visible = [
        "Action<int> a = Repo => Repo.ToString(); Repo.Clear();",
        "Action a = () => { int Repo = 1; }; Repo.Clear();",
        "void F(int Repo) { } F(1); Repo.Clear();",
        "void F() { var Repo = 1; } F(); Repo.Clear();",
        "try { } catch (Exception Repo) { } Repo.Clear();",
        "{ var Repo = 1; } Repo.Clear();",
        "Repo.Clear(); { var Repo = 1; }",
        "if (true) { var Repo = 1; } Repo.Clear();",
        "foreach (var Repo in items) { } Repo.Clear();",
        "for (int Repo = 0; Repo < 1; Repo++) { } Repo.Clear();",
        "using (var Repo = Open()) { } Repo.Clear();",
        "var q = from Repo in items select Repo; Repo.Clear();",
        "switch (1) { case 1: var Repo = 1; break; } Repo.Clear();",
        "while (next is int Repo) { } Repo.Clear();",
        "Func<object, bool> f = x => x is int Repo; Repo.Clear();",
    ];
    // Here the name is a variable where the call is written.
    let hidden = [
        "var Repo = Open(); Repo.Clear();",
        "Action<Other> a = Repo => Repo.Clear();",
        "Action<Other> a = (Repo) => { Repo.Clear(); };",
        "void F(Other Repo) { Repo.Clear(); }",
        "try { } catch (Exception Repo) { Repo.Clear(); }",
        "foreach (var Repo in items) { Repo.Clear(); }",
        "if (next is Other Repo) { } Repo.Clear();",
        "Read(out var Repo); Repo.Clear();",
        "switch (1) { case 1: var Repo = Open(); break; case 2: Repo.Clear(); break; }",
        "var q = from Repo in items select Repo.Clear();",
        "{ var Repo = Open(); { Repo.Clear(); } }",
    ];
    let mut members = String::new();
    let mut calls = String::new();
    for (i, body) in visible.iter().chain(&hidden).enumerate() {
        members += &format!("void M{i}() {{ {body} }}\n");
        calls += &format!("M{i}(); ");
    }
    let form = form("using Data;", "Acme.Ui", &members, &calls);
    let dir = sources(&[("Form.cs", &form), ("Data.cs", data)]);
    let out = trace(dir.path());
    for i in 0..visible.len() + hidden.len() {
        let from = format!("Acme.Ui.OrderForm.M{i}");
        let found = links(&out, &from, "Data.Repo.Clear");
        let typed = i < visible.len();
        assert_eq!(!found.is_empty(), typed, "{i}: {out}");
    }
}

#[test]
fn a_local_does_not_outlive_its_scope_where_a_field_has_its_name() {
    let other = "namespace Acme.Data { class Depot { public void Save() { } } }";
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "OrderStore store;",
        "using (var store = new Depot()) { store.Save(); } store.Save();",
    );
    let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE), ("Depot.cs", other)]);
    let out = trace(dir.path());
    assert_confirmed(&out, SAVE, 1);
    assert_confirmed(&out, "Acme.Data.Depot.Save", 1);
}

#[test]
fn an_explicit_implementation_hides_no_type() {
    let data = "namespace Data { public class Repo { public static void Clear() { } } }";
    let form = r#"using Data;
namespace Acme.Ui {
    class OrderForm : IActions {
        void Init() { this.btn.Text = "Go"; this.btn.Click += Go_Click; }
        void Go_Click(object sender, EventArgs e) { Repo.Clear(); }
        void IActions.Repo() { }
        event EventHandler IActions.Data { add { } remove { } }
    }
}
"#;
    let dir = sources(&[("Form.cs", form), ("Data.cs", data)]);
    let out = trace(dir.path());
    assert_confirmed(&out, "Data.Repo.Clear", 1);
}
