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
