//! Preserve the historical fixture notation and procedure envelope independently.
use super::*;
use sha2::{Digest, Sha256};

const ORIGINAL: &str = include_str!("../../../tests/fixtures/sql-parser/original.tsv");
const PREFIX: &str =
    "CREATE PROCEDURE dbo.Probe @flag int, @input nvarchar(128) AS\nBEGIN\nDECLARE @rc int;\n";

pub(super) struct Recovered {
    number: usize,
    group: &'static str,
    id: &'static str,
    expected: BTreeSet<String>,
    pub(super) sql: String,
}

fn translate(item: &str) -> String {
    if item == "?" {
        return "!".to_string();
    }
    let (prefix, value) = item.strip_prefix('~').map_or(("", item), |v| ("?", v));
    let (action, name) = value.split_once(':').expect("reference kind and name");
    let verb = match action {
        "R" => "SELECT",
        "I" => "INSERT",
        "U" => "UPDATE",
        "D" => "DELETE",
        "E" => "EXEC",
        _ => panic!("unknown operation {action}"),
    };
    format!("{prefix}{verb}:{name}")
}

pub(super) fn recovered() -> Vec<Recovered> {
    ORIGINAL
        .lines()
        .enumerate()
        .map(|(i, line)| {
            let fields = line.split('\t').collect::<Vec<_>>();
            assert_eq!(fields.len(), 5);
            assert_eq!(fields[0], format!("{:02}", i + 1));
            Recovered {
                number: i + 1,
                group: fields[1],
                id: fields[2],
                expected: fields[3].split_ascii_whitespace().map(translate).collect(),
                sql: format!("{PREFIX}{}\nEND;", fields[4]),
            }
        })
        .collect()
}

#[test]
fn both_corpora_and_the_original_envelope_are_frozen() {
    for (raw, expected) in [
        (
            ORIGINAL,
            "1e0df0f33f6b11e47aba110a79fe41fd10b9cb7f1c6727f46a34bee28f7ca011",
        ),
        (
            CORPUS,
            "c1b54d3b65b93b7080c496eba329cfbae5ecaecee40384fda6a3064ec028a1b3",
        ),
    ] {
        let lf = raw.lines().collect::<Vec<_>>().join("\n");
        assert_eq!(format!("{:x}", Sha256::digest(lf.as_bytes())), expected);
    }
    let rows = recovered();
    assert_eq!(rows.len(), 47);
    assert_eq!(
        rows.iter().take(35).map(|r| r.sql.len()).sum::<usize>(),
        5_394
    );
    assert_eq!(rows.iter().map(|r| r.sql.len()).sum::<usize>(), 7_272);
    assert_eq!(rows.iter().map(|r| r.expected.len()).sum::<usize>(), 68);
    assert_eq!(
        rows[19].expected,
        BTreeSet::from(["SELECT:dbo.Item.History".to_string()])
    );
    assert_eq!(rows[38].id, "two-scope");
    assert_eq!(rows[41].id, "cte-join");
    assert_eq!(rows.len() + cases().len(), 94);
}

// The old evaluator flattened an identifier containing a literal period.
// Keep the raw comparison and recognize only the exact alternate set for #20.
fn semantic_match(case: &Recovered, actual: &BTreeSet<String>) -> bool {
    if case.number == 20 {
        actual.len() == 1 && actual.contains("SELECT:dbo.[Item.History]")
    } else {
        *actual == case.expected
    }
}

#[derive(Default)]
struct Scores {
    total: usize,
    exact: usize,
    semantic: usize,
}

#[test]
fn quoted_dot_preserves_a_single_leaf_and_has_no_general_name_rewrite() {
    let original = recovered();
    let dot = &original[19];
    let (facts, _) = Reader::TreeSitter.extract(&dot.sql).unwrap();
    let actual = references(&facts);
    assert_ne!(dot.expected, actual);
    assert!(semantic_match(dot, &actual));
    assert!(!semantic_match(dot, &dot.expected));
    assert!(!semantic_match(&original[18], &actual));
    let mut extra = actual;
    extra.insert("!".into());
    assert!(!semantic_match(dot, &extra));
}

impl Scores {
    fn count(&mut self, exact: bool, semantic: bool) {
        self.total += 1;
        self.exact += usize::from(exact);
        self.semantic += usize::from(semantic);
    }
}

#[test]
fn combined_94_keeps_both_sets_of_previous_successes() {
    let historical_misses = [11, 12, 13, 14, 15, 16, 17, 20, 25, 42, 43, 44, 46, 47];
    let newer_legacy_misses = [
        "b08", "c02", "c03", "c04", "c05", "c06", "c07", "c08", "c10", "s03", "s04", "s05", "x02",
        "x03",
    ];
    let mut failed = Vec::new();
    for reader in [Reader::Legacy, Reader::TreeSitter] {
        let mut old = Scores::default();
        let mut recent = Scores::default();
        let mut lost_original = Vec::new();
        let mut lost_new = Vec::new();
        for case in recovered() {
            let (facts, _) = reader.extract(&case.sql).unwrap();
            assert_eq!(facts.procedures.len(), 1, "{:02}", case.number);
            assert_eq!(facts.procedures[0].name, "dbo.Probe");
            let actual = references(&facts);
            let exact = actual == case.expected;
            let semantic = semantic_match(&case, &actual);
            old.count(exact, semantic);
            if !exact || matches!(case.number, 39 | 42 | 43 | 44 | 46 | 47) {
                println!(
                    "{reader:?} original/{:02}/{}/{} exact={exact} semantic={semantic} expected={:?} actual={actual:?}",
                    case.number, case.group, case.id, case.expected
                );
            }
            if !semantic && !historical_misses.contains(&case.number) {
                lost_original.push(case.number);
            }
            if reader == Reader::TreeSitter && !semantic && matches!(case.number, 39 | 42) {
                failed.push(format!(
                    "unresolved historical scope defect {:02}",
                    case.number
                ));
            }
        }
        for case in cases() {
            let actual = score(reader, &case).unwrap();
            let exact = actual == case.expected;
            recent.count(exact, exact);
            if !exact {
                println!(
                    "{reader:?} new/{} expected={:?} actual={actual:?}",
                    case.id, case.expected
                );
                if !newer_legacy_misses.contains(&case.id) {
                    lost_new.push(case.id);
                }
            }
        }
        println!(
            "{reader:?} original {}/{} raw, {}/{} semantic | new {}/{} | combined {}/94 raw, {}/94 semantic",
            old.exact,
            old.total,
            old.semantic,
            old.total,
            recent.exact,
            recent.total,
            old.exact + recent.exact,
            old.semantic + recent.semantic
        );
        println!("{reader:?} lost original {lost_original:?}, lost new {lost_new:?}");
        assert_eq!((old.total, recent.total), (47, 47));
        if !lost_original.is_empty()
            || !lost_new.is_empty()
            || (reader == Reader::TreeSitter && recent.exact != 47)
        {
            failed.push(format!(
                "{reader:?}: lost original {lost_original:?}, lost new {lost_new:?}, new {}/47",
                recent.exact
            ));
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}
