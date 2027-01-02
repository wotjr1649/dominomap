//! A call reaches an inherited method, and a cast types its receiver. Every
//! source here is invented.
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

const FROM: &str = "Acme.Ui.OrderForm.Go_Click";

// The handler of `from` reaches exactly these, each with this confidence.
fn assert_links(out: &str, from: &str, expected: &[(&str, &str)], others: &[&str]) {
    for (to, confidence) in expected {
        assert_eq!(links(out, from, to), [*confidence], "{from} -> {to}: {out}");
    }
    for to in others {
        assert!(links(out, from, to).is_empty(), "{from} -> {to}: {out}");
    }
}

// The line that reports a call of `from` that reached nothing.
fn gap<'a>(out: &'a str, from: &str, call: &str) -> &'a str {
    out.lines()
        .find(|line| line.starts_with(&format!("{from}\t?\t")) && line.contains(call))
        .unwrap_or_default()
}

const STORE: &str = r#"namespace Acme.Data {
    public class Store {
        public void Save() { }
        public static void Clear() { }
        public void Keep() { }
    }
}
"#;

#[test]
fn an_ordinary_receiver_takes_the_nearest_inherited_method() {
    let middle = "namespace Acme.Data { public class MiddleStore : Store { } }";
    let local = "namespace Acme.Data { public class LocalStore : MiddleStore { } }";
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "LocalStore store; LocalStore Current { get; set; }",
        "store.Save(); Current.Save(); var local = new LocalStore(); local.Save();
         new LocalStore().Save(); this.store.Save();",
    );
    let dir = sources(&[
        ("Form.cs", &form),
        ("Store.cs", STORE),
        ("Middle.cs", middle),
        ("Local.cs", local),
    ]);
    let base = "Acme.Data.Store.Save";
    let nearer = "Acme.Data.MiddleStore.Save";
    let check = |to: &str, count: usize| {
        let out = trace(dir.path());
        assert_eq!(links(&out, FROM, to), vec!["confirmed"; count], "{out}");
        out
    };
    check(base, 5);
    // A method that an ancestor gains or loses reaches the untouched caller.
    let declared = middle.replace("{ } }", "{ public void Save() { } } }");
    write(dir.path(), "Middle.cs", &declared);
    let out = check(nearer, 5);
    assert!(links(&out, FROM, base).is_empty(), "{out}");
    write(dir.path(), "Middle.cs", middle);
    check(base, 5);
    // So does a base list that an ancestor changes.
    write(dir.path(), "Middle.cs", &middle.replace(" : Store", ""));
    let out = check(base, 0);
    assert!(
        out.contains("No matching definition for LocalStore.Save"),
        "{out}"
    );
    write(dir.path(), "Middle.cs", middle);
    check(base, 5);
}

#[test]
fn a_static_call_through_a_derived_name_reaches_the_base() {
    let local = "namespace Acme.Data { public class LocalStore : Store { } }";
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "",
        "LocalStore.Clear(); LocalStore.Keep();",
    );
    let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE), ("Local.cs", local)]);
    let out = trace(dir.path());
    assert_links(
        &out,
        FROM,
        &[("Acme.Data.Store.Clear", "confirmed")],
        &["Acme.Data.Store.Keep"],
    );
    write(dir.path(), "Local.cs", &local.replace(" : Store", ""));
    let out = trace(dir.path());
    assert!(
        links(&out, FROM, "Acme.Data.Store.Clear").is_empty(),
        "{out}"
    );
}

#[test]
fn a_call_without_a_receiver_reaches_a_base() {
    let base = "namespace Acme.Ui {
        public class Screen {
            protected void Audit() { }
            public static void Reset() { }
            private void Hidden() { }
        }
        public class Panel : Screen { } }";
    let form = form(
        "",
        "Acme.Ui",
        "",
        "Audit(); Reset(); base.Audit(); Hidden();",
    )
    .replace("class OrderForm", "class OrderForm : Panel");
    let dir = sources(&[("Form.cs", &form), ("Base.cs", base)]);
    let out = trace(dir.path());
    let audit = "Acme.Ui.Screen.Audit";
    assert_eq!(links(&out, FROM, audit), ["confirmed"; 2], "{out}");
    assert_links(
        &out,
        FROM,
        &[("Acme.Ui.Screen.Reset", "confirmed")],
        &["Acme.Ui.Screen.Hidden"],
    );
}

// `Wide : Narrow` where C# chooses by hiding and overload rules.
const SHAPES: &str = r#"using System;
namespace Acme.Data {
    public class Order { }
    public class Narrow {
        public void Text(string value) { }
        public virtual void Draw(int value) { }
        public virtual void Paint(int value) { }
        public void Fresh(int value) { }
        public void Omit(int value) { }
        public void Gather(int first, int second) { }
        public void Any(Order value) { }
        public void Held() { }
        public void Count() { }
    }
    public class Wide : Narrow {
        public void Text(int value) { }
        public override void Draw(int value) { }
        public override void Paint(int value) { }
        public void Paint(object value) { }
        public new void Fresh(int value) { }
        public void Omit(int value, int other = 0) { }
        public void Gather(params int[] values) { }
        public void Any(string value) { }
        public Action Held;
        public int Count { get; set; }
    }
    public class Wider : Wide { }
}
"#;

#[test]
fn hiding_and_overloads_follow_csharp() {
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "Wider wider; Order order;",
        r#"wider.Text("a"); wider.Text(1); wider.Draw(2); wider.Paint(3); wider.Fresh(4);
           wider.Omit(5); wider.Gather(6, 7); wider.Any(Read()); wider.Held(); wider.Count();"#,
    );
    let dir = sources(&[("Form.cs", &form), ("Shapes.cs", SHAPES)]);
    let out = trace(dir.path());
    let narrow = |name: &str| format!("Acme.Data.Narrow.{name}");
    let wide = |name: &str| format!("Acme.Data.Wide.{name}");
    let certain = [
        narrow("Text"),
        wide("Text"),
        wide("Draw"),
        wide("Paint(object)"),
        wide("Fresh"),
        narrow("Count"),
    ];
    for to in &certain {
        assert_eq!(links(&out, FROM, to), ["confirmed"], "{to}: {out}");
    }
    // The reader cannot tell which of these applies.
    for to in [
        wide("Omit"),
        narrow("Omit"),
        wide("Gather"),
        narrow("Gather"),
    ] {
        assert!(
            !links(&out, FROM, &to).contains(&"confirmed"),
            "{to}: {out}"
        );
    }
    assert_eq!(links(&out, FROM, &narrow("Omit")), ["inferred"], "{out}");
    assert_eq!(links(&out, FROM, &narrow("Gather")), ["inferred"], "{out}");
    assert_eq!(links(&out, FROM, &wide("Any")), ["inferred"], "{out}");
    assert_eq!(links(&out, FROM, &narrow("Any")), ["inferred"], "{out}");
    for to in [
        narrow("Draw"),
        narrow("Paint"),
        wide("Paint(int)"),
        narrow("Fresh"),
        narrow("Held"),
    ] {
        assert!(links(&out, FROM, &to).is_empty(), "{to}: {out}");
    }
    assert!(!gap(&out, FROM, "Wider.Held").is_empty(), "{out}");
}

#[test]
fn an_override_runs_in_place_of_the_method_it_overrides() {
    let types = "namespace Acme.Data {
        public abstract class Repo<T> {
            public abstract void Add(T item);
            public virtual void Drop(int id) { }
        }
        public class Order { }
        public class OrderRepo : Repo<Order> {
            public override void Add(Order item) { }
            public override void Drop(int id) { }
        }
        public class AuditRepo : OrderRepo { } }";
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "AuditRepo repo; Repo<Order> plain;",
        "repo.Add(Read()); repo.Drop(1); plain.Drop(2);",
    );
    let dir = sources(&[("Form.cs", &form), ("Types.cs", types)]);
    let out = trace(dir.path());
    assert_links(
        &out,
        FROM,
        &[
            ("Acme.Data.OrderRepo.Add", "confirmed"),
            ("Acme.Data.OrderRepo.Drop", "confirmed"),
            ("Acme.Data.Repo<>.Drop", "confirmed"),
        ],
        &["Acme.Data.Repo<>.Add"],
    );
}

#[test]
fn private_members_and_unrelated_protected_ones_are_not_reached() {
    let types = "namespace Acme.Data {
        public class Vault { private void Open() { } protected void Peek() { } }
        public class Safe : Vault { } }";
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "Safe safe;",
        "safe.Open(); safe.Peek();",
    );
    let dir = sources(&[("Form.cs", &form), ("Types.cs", types)]);
    let out = trace(dir.path());
    for name in ["Open", "Peek"] {
        let to = format!("Acme.Data.Vault.{name}");
        assert!(links(&out, FROM, &to).is_empty(), "{out}");
        let call = format!("No matching definition for Safe.{name}");
        assert!(out.contains(&call), "{out}");
    }
}

#[test]
fn two_candidate_bases_stay_inferred() {
    let types = "namespace Acme.North { public class Store { public void Save() { } } }
        namespace Acme.South { public class Store { public void Save() { } } }";
    let local = "using Acme.North; using Acme.South;
        namespace Acme.Data { public class LocalStore : Store { } }";
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "LocalStore store;",
        "store.Save();",
    );
    let dir = sources(&[("Form.cs", &form), ("Types.cs", types), ("Local.cs", local)]);
    let out = trace(dir.path());
    assert_links(
        &out,
        FROM,
        &[
            ("Acme.North.Store.Save", "inferred"),
            ("Acme.South.Store.Save", "inferred"),
        ],
        &[],
    );
    let one = local.replace(" using Acme.South;", "");
    write(dir.path(), "Local.cs", &one);
    let out = trace(dir.path());
    assert_links(
        &out,
        FROM,
        &[("Acme.North.Store.Save", "confirmed")],
        &["Acme.South.Store.Save"],
    );
}

#[test]
fn an_unscanned_base_is_named() {
    let types = "namespace Acme.Data {
        public class Screen : Vendor.Form { public void Keep() { } }
        public interface IRead { void Load(); }
        public interface IBoth : Vendor.IRead, IRead { } }";
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "Screen screen; IBoth both;",
        "screen.Keep(); screen.Show(); both.Load();",
    );
    let dir = sources(&[("Form.cs", &form), ("Types.cs", types)]);
    let out = trace(dir.path());
    assert_links(
        &out,
        FROM,
        &[
            ("Acme.Data.Screen.Keep", "confirmed"),
            ("Acme.Data.IRead.Load", "inferred"),
        ],
        &[],
    );
    let reason =
        "No matching definition for Screen.Show | a base outside the sources may declare Show";
    assert!(out.contains(reason), "{out}");
}

#[test]
fn an_interface_takes_members_from_those_it_extends() {
    let types = "namespace Acme.Data {
        public interface IRead { void Load(); }
        public interface IEdit : IRead { } }";
    let form = form("using Acme.Data;", "Acme.Ui", "IEdit edit;", "edit.Load();");
    let dir = sources(&[("Form.cs", &form), ("Types.cs", types)]);
    let out = trace(dir.path());
    assert_links(&out, FROM, &[("Acme.Data.IRead.Load", "confirmed")], &[]);
}

// A generated client implements its contract twice: an explicit member that
// only the interface reaches, and a public one that casts to it.
const CLIENT: &str = r#"namespace Acme.Client {
    [ServiceContractAttribute(ConfigurationName="Client.IOrders")]
    public interface IOrders {
        [OperationContractAttribute(Action="http://tempuri.org/IOrders/Save")]
        void Save(int id);
    }
    public partial class OrderClient : System.ServiceModel.ClientBase<Acme.Client.IOrders>, Acme.Client.IOrders {
        void Acme.Client.IOrders.Save(int id) { base.Channel.Save(id); }
        public void Save(int id) { ((Acme.Client.IOrders)(this)).Save(id); }
        public void Again(int id) { this.Save(id); }
    }
}
"#;

const SERVER: &str = r#"namespace Acme.Client {
    public class Orders : IOrders { public void Save(int id) { } }
}
"#;

#[test]
fn a_generated_client_is_reached_as_csharp_reaches_it() {
    let wrapper = "namespace Acme.Ui { class LocalClient : Acme.Client.OrderClient { } }";
    let form = form(
        "",
        "Acme.Ui",
        "LocalClient local; Acme.Client.OrderClient client;",
        "local.Save(1); client.Save(2); local.Again(3);",
    );
    let dir = sources(&[
        ("Form.cs", &form),
        ("Wrapper.cs", wrapper),
        ("Reference.cs", CLIENT),
        ("Server.cs", SERVER),
    ]);
    let out = trace(dir.path());
    let save = "Acme.Client.OrderClient.Save(int)";
    let explicit = "Acme.Client.OrderClient.IOrders.Save(int)";
    let operation = "Acme.Client.IOrders.Save";
    assert_eq!(links(&out, FROM, save), ["confirmed"; 2], "{out}");
    assert!(links(&out, FROM, explicit).is_empty(), "{out}");
    assert_links(&out, save, &[(operation, "confirmed")], &[explicit]);
    assert_links(
        &out,
        "Acme.Client.OrderClient.Again",
        &[(save, "confirmed")],
        &[explicit],
    );
    assert_links(
        &out,
        operation,
        &[("Acme.Client.Orders.Save", "confirmed")],
        &[],
    );
}

const WRITER: &str = r#"namespace Acme.Data {
    public interface IStore { void Write(); }
    public class Writer { public void Flush() { } }
}
"#;

#[test]
fn a_cast_gives_the_receiver_the_written_type() {
    let calls = [
        "((IStore)(this)).Write();",
        "((IStore)this).Write();",
        "(((IStore)((this)))).Write();",
        "(next as IStore).Write();",
        "(next as IStore)?.Write();",
        "((IStore)next)?.Write();",
        "((Acme.Data.IStore)base.Channel).Write();",
        "var store = next as IStore; store.Write();",
    ];
    let mut members = String::new();
    let mut body = String::new();
    for (i, call) in calls.iter().enumerate() {
        members += &format!("void M{i}() {{ {call} }}\n");
        body += &format!("M{i}(); ");
    }
    members += "void Own() { }\n";
    body += "(this).Own();";
    let form = form("using Acme.Data;", "Acme.Ui", &members, &body);
    let dir = sources(&[("Form.cs", &form), ("Writer.cs", WRITER)]);
    let out = trace(dir.path());
    for i in 0..calls.len() {
        let from = format!("Acme.Ui.OrderForm.M{i}");
        assert_links(&out, &from, &[("Acme.Data.IStore.Write", "confirmed")], &[]);
    }
    assert_links(&out, FROM, &[("Acme.Ui.OrderForm.Own", "confirmed")], &[]);
}

#[test]
fn a_cast_type_is_followed_when_it_changes_elsewhere() {
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "",
        "((LocalWriter)next).Flush(); ((IExternal)next).Write();",
    );
    let local = "namespace Acme.Data { public class LocalWriter : Writer { } }";
    let dir = sources(&[
        ("Form.cs", &form),
        ("Writer.cs", WRITER),
        ("Local.cs", local),
    ]);
    let flush = "Acme.Data.Writer.Flush";
    let out = trace(dir.path());
    assert_links(
        &out,
        FROM,
        &[(flush, "confirmed")],
        &["Acme.Data.IStore.Write"],
    );
    let gone = "No matching definition for IExternal.Write";
    assert!(out.contains(gone), "{out}");
    // The cast type, which only the untouched caller writes, changes its base.
    write(dir.path(), "Local.cs", &local.replace(" : Writer", ""));
    let out = trace(dir.path());
    assert!(links(&out, FROM, flush).is_empty(), "{out}");
    assert!(
        out.contains("No matching definition for LocalWriter.Flush"),
        "{out}"
    );
    write(dir.path(), "Local.cs", local);
    let out = trace(dir.path());
    assert_links(&out, FROM, &[(flush, "confirmed")], &[]);
}

#[test]
fn an_inherited_method_carries_a_button_to_a_table() {
    let store = r#"namespace Acme.Data {
        public class Store {
            private SqlDataAdapter adapter;
            private void Init() {
                this.adapter.SelectCommand.CommandText = "dbo.SaveOrder";
                this.adapter.SelectCommand.CommandType = CommandType.StoredProcedure;
            }
            public void Save() { adapter.Fill(null); }
        }
        public class LocalStore : Store { } }"#;
    let sql = "CREATE PROCEDURE dbo.SaveOrder AS BEGIN UPDATE dbo.Orders SET Saved = 1; END";
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "object held;",
        "((LocalStore)held).Save();",
    );
    let dir = sources(&[("Form.cs", &form), ("Store.cs", store), ("Orders.sql", sql)]);
    let out = trace(dir.path());
    assert_links(&out, FROM, &[("Acme.Data.Store.Save", "confirmed")], &[]);
    assert!(out.contains("dbo.Orders"), "{out}");
}

#[test]
fn a_type_argument_replaces_the_parameter_before_hiding() {
    let types = "namespace Acme.Data {
        public class Repo<T> { public void Save(T item) { } }
        public class Numbers : Repo<int> { public void Save(string text) { } }
        public class Names : Repo<string> { public void Save(string text) { } }
        public class Deep : Numbers { } }";
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "Numbers numbers; Deep deep; Names names;",
        "numbers.Save(1); deep.Save(2); names.Save(Read());",
    );
    let dir = sources(&[("Form.cs", &form), ("Types.cs", types)]);
    let out = trace(dir.path());
    // Repo<int>.Save(int) is not what Save(string) declares, Repo<string>'s is.
    assert_eq!(
        links(&out, FROM, "Acme.Data.Repo<>.Save"),
        ["confirmed", "confirmed"],
        "{out}"
    );
    assert_links(
        &out,
        FROM,
        &[("Acme.Data.Names.Save", "confirmed")],
        &["Acme.Data.Numbers.Save"],
    );
}

#[test]
fn a_call_on_base_ignores_the_members_of_its_own_class() {
    let types = "namespace Acme.Data {
        public class Store { public void Save() { } }
        public class Local : Store {
            public new System.Action Save;
            public void Flush() { base.Save(); } } }";
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "Local local;",
        "local.Flush();",
    );
    let dir = sources(&[("Form.cs", &form), ("Types.cs", types)]);
    let out = trace(dir.path());
    assert_links(
        &out,
        "Acme.Data.Local.Flush",
        &[("Acme.Data.Store.Save", "confirmed")],
        &[],
    );
}

#[test]
fn a_dialog_opened_through_base_is_still_one() {
    let form = "namespace Acme.Ui {
        class OrderForm : Form {
            void Init() { this.btn.Text = \"Go\"; this.btn.Click += Go_Click; }
            void Go_Click(object sender, EventArgs e) { base.ShowDialog(); }
        } }";
    let dir = sources(&[("Form.cs", form)]);
    let out = trace(dir.path());
    assert!(out.contains("WinForms dialog call"), "{out}");
    assert!(!out.contains("No matching base definition"), "{out}");
}

#[test]
fn an_integer_constant_can_reach_an_unsigned_parameter() {
    let types = "namespace Acme.Data {
        public class Wide { public void Put(long value) { } }
        public class Narrow : Wide { public void Put(uint value) { } }
        public class Only { public void Put(ulong value) { } } }";
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "Narrow narrow; Only only;",
        "narrow.Put(1); only.Put(2);",
    );
    let dir = sources(&[("Form.cs", &form), ("Types.cs", types)]);
    let out = trace(dir.path());
    // A constant picks the uint overload, a variable the long one.
    assert_links(
        &out,
        FROM,
        &[
            ("Acme.Data.Narrow.Put", "inferred"),
            ("Acme.Data.Wide.Put", "inferred"),
            ("Acme.Data.Only.Put", "confirmed"),
        ],
        &[],
    );
}

#[test]
fn a_generic_method_takes_only_the_type_arguments_it_declares() {
    let types = "namespace Acme.Data {
        public class Order { }
        public class Root {
            public void Load() { }
            public T Get<T>(int id) { return default; } }
        public class Mid : Root {
            public void Load<T>() { }
            public Order Get(int id) { return null; } }
        public class Leaf : Mid { } }";
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "Leaf leaf;",
        "leaf.Load(); leaf.Get<Order>(5);",
    );
    let dir = sources(&[("Form.cs", &form), ("Types.cs", types)]);
    let out = trace(dir.path());
    // Nothing infers `T` of `Load<T>()`, so it is not certain that it hides.
    assert_links(
        &out,
        FROM,
        &[("Acme.Data.Root.Get", "confirmed")],
        &["Acme.Data.Mid.Get"],
    );
    let root = links(&out, FROM, "Acme.Data.Root.Load");
    let mid = links(&out, FROM, "Acme.Data.Mid.Load");
    assert_eq!(root, ["inferred"], "{out}");
    assert!(mid.iter().all(|found| *found == "inferred"), "{out}");
    // The other way round: a written type argument passes over `Load()`.
    let swapped = types
        .replace("public void Load() { }", "public void Load<T>() { }")
        .replace(
            "public void Load<T>() { }\n            public Order",
            "public void Load() { }\n            public Order",
        );
    write(dir.path(), "Types.cs", &swapped);
    write(dir.path(), "Form.cs", &form_with("leaf.Load<int>();"));
    let out = trace(dir.path());
    assert_links(
        &out,
        FROM,
        &[("Acme.Data.Root.Load", "confirmed")],
        &["Acme.Data.Mid.Load"],
    );
}

fn form_with(body: &str) -> String {
    form("using Acme.Data;", "Acme.Ui", "Leaf leaf;", body)
}

#[test]
fn a_delegate_member_of_any_name_is_what_is_called() {
    let store = "namespace Acme.Data { public class Root { public void Save() { } } }";
    let types = "namespace Acme.Data {
        public delegate void Saver();
        public class Settings { }
        public class Declared : Root { public new Saver Save; }
        public class Library : Root { public new System.Threading.ThreadStart Save; }
        public class Plain : Root { public new Settings Save { get; set; } } }";
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "Declared declared; Library library; Plain plain;",
        "declared.Save(); library.Save(); plain.Save();",
    );
    let dir = sources(&[("Form.cs", &form), ("Store.cs", store), ("Types.cs", types)]);
    let out = trace(dir.path());
    // A scanned class is no delegate, and an unscanned type may be one.
    assert_eq!(
        links(&out, FROM, "Acme.Data.Root.Save"),
        ["inferred", "confirmed"],
        "{out}"
    );
    assert!(
        out.contains("No matching definition for Declared.Save"),
        "{out}"
    );
    // The declaration of the member's type changes what an unedited caller does.
    write(
        dir.path(),
        "Types.cs",
        &types.replace("public delegate void Saver();", ""),
    );
    let out = trace(dir.path());
    assert_eq!(
        links(&out, FROM, "Acme.Data.Root.Save"),
        ["inferred", "inferred", "confirmed"],
        "{out}"
    );
    write(
        dir.path(),
        "Saver.cs",
        "namespace Acme.Data { public class Saver { } }",
    );
    let out = trace(dir.path());
    assert_eq!(
        links(&out, FROM, "Acme.Data.Root.Save"),
        ["confirmed", "inferred", "confirmed"],
        "{out}"
    );
    write(
        dir.path(),
        "Saver.cs",
        "namespace Acme.Data { public delegate void Saver(); }",
    );
    let check = || {
        let out = trace(dir.path());
        assert_eq!(
            links(&out, FROM, "Acme.Data.Root.Save"),
            ["inferred", "confirmed"],
            "{out}"
        );
    };
    check();
    // An edit of the caller alone still reads what the member's type is.
    write(
        dir.path(),
        "Form.cs",
        &form.replace("declared.Save();", "declared.Save(); ;"),
    );
    check();
}

#[test]
fn a_cast_to_an_unscanned_type_is_reported_only_for_a_scanned_name() {
    let form = form(
        "using Acme.Data;",
        "Acme.Ui",
        "object grid;",
        "((ISupportInitialize)(grid)).BeginInit(); (grid as System.ComponentModel.ISupportInitialize).EndInit();",
    );
    let other = "namespace Acme.Data { public class Other { public void Idle() { } } }";
    let dir = sources(&[("Form.cs", &form), ("Store.cs", STORE), ("Other.cs", other)]);
    let out = trace(dir.path());
    assert!(
        !out.contains("BeginInit") && !out.contains("EndInit"),
        "{out}"
    );
    // A scanned method of that name may be what such a call reaches.
    write(
        dir.path(),
        "Other.cs",
        "namespace Acme.Data { public class Other { public void BeginInit() { } public void EndInit() { } } }",
    );
    let out = trace(dir.path());
    assert!(gap(&out, FROM, "BeginInit").contains("unresolved"), "{out}");
    assert!(gap(&out, FROM, "EndInit").contains("unresolved"), "{out}");
}
