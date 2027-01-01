use std::{fs, path::Path, process::Command};

use rusqlite::Connection;
use tempfile::tempdir;

const DIALOG: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/dialog");

fn run(work: &Path, root: &Path, direction: &str, target: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_dominomap"))
        .current_dir(work)
        .args([direction, target, "--details", "--root"])
        .arg(root)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    for row in text.lines().skip(2) {
        let fields: Vec<_> = row.split('\t').collect();
        assert_eq!(fields.len(), 6);
        let line = fields[5].parse::<usize>().unwrap();
        assert!(
            fs::read_to_string(root.join(fields[4]))
                .unwrap()
                .lines()
                .nth(line - 1)
                .is_some_and(|s| !s.trim().is_empty()),
            "{row}"
        );
    }
    text
}

fn trace(work: &Path, target: &str) -> String {
    run(work, Path::new(DIALOG), "trace", target)
}

fn line<'a>(report: &'a str, fragment: &str) -> &'a str {
    report
        .lines()
        .find(|r| r.contains(fragment))
        .unwrap_or_else(|| panic!("Missing {fragment} in {report}"))
}

#[test]
fn opening_and_refreshing_a_dialog_does_not_click_its_buttons() {
    let dir = tempdir().unwrap();
    let view = trace(dir.path(), "배송 편집");
    let open = line(&view, "new ShipmentEditor(");
    assert!(open.contains("row[ShipmentId], row[Memo]") && open.contains("parameters (id, note)"));
    assert!(view.contains("ShipmentEditor.ShipmentEditor\tDispatch.ShipmentEditor.ApplyValues"));
    assert!(view.contains("Write this.shipmentId from id"));
    assert!(view.contains("Write this.memo from note"));
    assert!(view.contains("dialog.ShowDialog(this) -> result"));
    let refresh = line(&view, "RefreshStatus(dialog.SavedId)");
    assert!(refresh.contains("if result == DialogResult.OK at line 26"));
    assert!(view.contains("Write this.status.Text from savedId.ToString()"));
    assert!(!view.contains("Persist") && !view.contains("dbo.") && !view.contains("Send_Click"));
    assert!(view.contains("unresolved 0"));
}

#[test]
fn distinguishes_approval_before_persist_from_sending_after_persist() {
    let dir = tempdir().unwrap();
    let accepted = trace(dir.path(), "승인 후 저장");
    let sent = trace(dir.path(), "저장 후 전송");
    let reverse = run(dir.path(), Path::new(DIALOG), "impact", "Shipments");
    for report in [&accepted, &sent, &reverse] {
        assert!(report.contains("rows.Rows.Add(id, note)"));
        assert!(report.contains("dbo.Shipments") && report.contains("Static INSERT"));
        assert!(
            report.contains("ShipmentId -> @ShipmentId at ShipmentAdapter.Designer.cs:15"),
            "{report}"
        );
        assert!(report.contains("Memo -> @Memo at ShipmentAdapter.Designer.cs:16"));
    }
    assert!(
        line(&accepted, "\tDispatch.ShipmentEditor.Persist\t")
            .contains("if carrier.TryAccept(shipmentId)")
    );
    assert!(!accepted.contains("carrier.Send("));
    let send = line(&sent, "carrier.Send(shipmentId, Channel.Express)");
    assert!(send.contains("skip if !Persist(shipmentId, memo) at line 49 (return at line 51)"));
    assert!(sent.find("\tDispatch.ShipmentEditor.Persist\t").unwrap() < sent.find(send).unwrap());
    assert!(
        sent.contains("Write SavedId from shipmentId")
            && sent.contains("Write DialogResult from DialogResult.OK")
    );
    assert!(!sent.contains("TryAccept("));
    assert!(reverse.contains("승인 후 저장") && reverse.contains("저장 후 전송"));
    assert!(reverse.contains("if carrier.TryAccept(shipmentId)"));
    assert!(!reverse.contains("배송 편집") && !reverse.contains("RefreshStatus"));
}

#[test]
fn follows_explicit_default_constructor_and_user_defined_dialog_method() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("Test.cs"),
        r#"
class Page {
    void Initialize() { this.open.Text = "Open"; this.open.Click += Click; }
    void Click() { var editor = new Panel(); editor.ShowDialog(); }
}
class Panel {
    public Panel() { LoadDefaults(); }
    void LoadDefaults() { this.code = Defaults.Code; }
    public void ShowDialog() { Record(); }
    void Record() { this.opened = true; }
}"#,
    )
    .unwrap();
    let answer = run(root, root, "trace", "Open");
    assert!(
        answer.contains("Panel.Panel\tPanel.LoadDefaults"),
        "{answer}"
    );
    assert!(
        answer.contains("Panel.ShowDialog\tPanel.Record"),
        "{answer}"
    );
    assert!(answer.contains("Write this.opened from true"));
}

#[test]
fn inherited_board_call_and_local_state_write_are_independent() {
    let dir = tempdir().unwrap();
    let notice = trace(dir.path(), "도착 알림");
    let change = trace(dir.path(), "상태 변경");
    assert!(line(&notice, "NotifyArrival(shipmentId)").contains("inherited"));
    assert!(
        line(&notice, "board.Receive(id, NoticeKind.Arrival)")
            .contains("Dispatch.ArrivalBoard.Receive")
    );
    assert!(
        notice.contains("Write this.currentId from id")
            && !notice.contains("ShipmentState.Arrived")
    );
    assert!(change.contains("Write this.state from ShipmentState.Arrived"));
    assert!(!change.contains("NotifyArrival") && !change.contains("board.Receive"));
}

#[test]
fn preserves_same_line_branches_keys_and_skip_evidence_without_copying_literals() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let file = root.join("Rows.cs");
    let source = r#"class Batch {
    void Wire() { this.save.Text = "Save"; this.save.Click += Store; }
    void Store() {
        foreach (DataRow row in changes) {
            if (row.RowState == DataRowState.Deleted) continue;
            var id = row["ParcelId"];
            row["BatchId"] = batchId;
            if (ready && Valid(id)) Push(id, "unlisted-hello", 123479); else Push(id, "unlisted-other", 987654);
        }
        Push(currentId, "unlisted-tail", 123475);
        if (mode == "unlisted-mode") this.status.Text = "unlisted-display";
    }
    bool Valid(object id) { return id != null; }
    void Push(object key, string text, int index) { this.selected = key; }
}"#;
    fs::write(&file, source).unwrap();
    let report = run(root, root, "trace", "Save");
    let calls: Vec<_> = report
        .lines()
        .filter(|l| l.contains("\tBatch.Push\t"))
        .collect();
    assert_eq!(calls.len(), 3, "{report}");
    assert!(
        calls[0].contains("if ready && Valid(id)")
            && calls[1].contains("else of ready && Valid(id)")
    );
    for call in &calls[..2] {
        assert!(call.contains("skip if row.RowState == DataRowState.Deleted"));
        assert!(call.contains("Push(id, <string>, <number>)") && call.ends_with("\tRows.cs\t8"));
    }
    assert!(!calls[2].contains("skip if"));
    assert!(line(&report, "Write row[BatchId] from batchId").contains("continue at line 5"));
    assert!(report.contains("Read row[ParcelId] into id"));
    assert!(report.contains("Write this.status.Text from <string> | if mode == <string>"));
    let db = Connection::open(root.join("dominomap.sqlite3")).unwrap();
    let facts: Vec<u8> = db
        .query_row("SELECT facts FROM contents", [], |r| r.get(0))
        .unwrap();
    for token in ["unlisted-", "123479", "987654", "123475"] {
        assert!(!report.contains(token) && !String::from_utf8_lossy(&facts).contains(token));
    }
    drop(db);
    fs::write(&file, source.replace("if (ready", "if (updated")).unwrap();
    let changed = run(root, root, "trace", "Save");
    assert!(changed.contains("if updated && Valid(id)") && !changed.contains("ready &&"));
    let fresh = tempdir().unwrap();
    assert_eq!(changed, run(fresh.path(), root, "trace", "Save"));
}
