use std::{fs, path::Path, process::Command};

use tempfile::tempdir;

const PANEL: &str = r#"
namespace Workshop {
    class Panel : MiddlePanel {
        void Initialize() {
            this.btn.Text = "Send status";
            this.btn.Click += Send_Click;
        }
        void Send_Click(object sender, EventArgs e) {
            Notify(7);
            this.Notify("ready");
            base.Notify(9);
            Unavailable();
        }
    }
}
"#;

const BASE: &str = r#"
namespace Workshop {
    class BasePanel {
        private StatusBoard board;
        protected void Notify(int orderId) { board.Send(orderId); }
        protected void Notify(string status) { }
        private void Unavailable() { }
    }
    class StatusBoard {
        public void Send(int orderId) { }
    }
}
"#;

fn trace(root: &Path) -> String {
    let report = Command::new(env!("CARGO_BIN_EXE_dominomap"))
        .current_dir(root)
        .args(["trace", "Send status", "--details"])
        .output()
        .unwrap();
    assert!(
        report.status.success(),
        "{}",
        String::from_utf8_lossy(&report.stderr)
    );
    String::from_utf8(report.stdout).unwrap()
}

#[test]
fn inherited_notifications_follow_the_nearest_overload_after_an_ancestor_edit() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("Panel.cs"), PANEL).unwrap();
    fs::write(root.join("BasePanel.cs"), BASE).unwrap();
    let middle = root.join("MiddlePanel.cs");
    fs::write(
        &middle,
        "namespace Workshop { class MiddlePanel : BasePanel { } }",
    )
    .unwrap();

    let first = trace(root);
    let inherited_int = "Workshop.Panel.Send_Click\tWorkshop.BasePanel.Notify(int)\tconfirmed";
    let inherited_string =
        "Workshop.Panel.Send_Click\tWorkshop.BasePanel.Notify(string)\tconfirmed";
    assert_eq!(first.matches(inherited_int).count(), 2, "{first}");
    assert!(first.contains(inherited_string), "{first}");
    assert!(first.contains("Workshop.BasePanel.Notify(int)\tWorkshop.StatusBoard.Send"));
    assert!(!first.contains("\tWorkshop.BasePanel.Unavailable\t"));

    fs::write(
        middle,
        "namespace Workshop { class MiddlePanel : BasePanel {
             protected void Notify(int orderId) { }
         } }",
    )
    .unwrap();
    let updated = trace(root);
    assert!(updated.contains("Workshop.Panel.Send_Click\tWorkshop.MiddlePanel.Notify"));
    assert!(updated.contains(inherited_string));
    assert!(!updated.contains(inherited_int));
}
