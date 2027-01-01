use std::collections::BTreeSet;

use super::{Operation, Reader, SqlFacts};

mod recovered;

const CORPUS: &str = include_str!("../../tests/fixtures/sql-parser/cases.tsv");
const GROUPS: [(char, &str, usize); 5] = [
    ('b', "basic", 10),
    ('c', "complex", 10),
    ('s', "string", 5),
    ('v', "variable", 10),
    ('x', "extra", 12),
];

struct Case<'a> {
    id: &'a str,
    expected: BTreeSet<String>,
    sql: &'a str,
}

fn cases() -> Vec<Case<'static>> {
    let mut lines = CORPUS.lines();
    assert_eq!(lines.next(), Some("id\texpected\tsql"));
    let cases: Vec<_> = lines
        .map(|line| {
            let mut columns = line.splitn(3, '\t');
            let id = columns.next().unwrap();
            let expected = columns.next().expect("expected references");
            Case {
                id,
                expected: expected
                    .split(',')
                    .filter(|value| *value != "-")
                    .map(str::to_owned)
                    .collect(),
                sql: columns.next().expect("synthetic T-SQL"),
            }
        })
        .collect();
    let ids: Vec<_> = GROUPS
        .iter()
        .flat_map(|(prefix, _, count)| (1..=*count).map(move |index| format!("{prefix}{index:02}")))
        .collect();
    assert_eq!(cases.iter().map(|case| case.id).collect::<Vec<_>>(), ids);
    cases
}

fn verb(operation: Operation) -> &'static str {
    match operation {
        Operation::Select => "SELECT",
        Operation::Insert => "INSERT",
        Operation::Update => "UPDATE",
        Operation::Delete => "DELETE",
    }
}

fn references(facts: &SqlFacts) -> BTreeSet<String> {
    let mut result = BTreeSet::new();
    for proc in &facts.procedures {
        for access in &proc.accesses {
            result.insert(format!("{}:{}", verb(access.operation), access.table));
        }
        for call in &proc.executions {
            if let Some(target) = &call.target {
                let prefix = if call.dynamic { "?" } else { "" };
                let operation = call.operation.map_or("EXEC", verb);
                result.insert(format!("{prefix}{operation}:{target}"));
            } else {
                result.insert("!".to_owned());
            }
        }
        if !proc.gaps.is_empty() {
            result.insert("!".to_owned());
        }
    }
    result
}

fn score(reader: Reader, case: &Case<'_>) -> Result<BTreeSet<String>, String> {
    let (facts, _) = reader.extract(case.sql).map_err(|err| format!("{err:#}"))?;
    if facts.procedures.len() != 1 || facts.procedures[0].name != "dbo.Example" {
        return Err(format!(
            "expected one procedure named dbo.Example, found {:?}",
            facts
                .procedures
                .iter()
                .map(|proc| proc.name.as_str())
                .collect::<Vec<_>>()
        ));
    }
    Ok(references(&facts))
}

#[test]
fn compares_dependency_sets_for_every_case() {
    let cases = cases();
    let mut totals = (0, 0);
    let mut legacy_misses = Vec::new();
    let mut new_misses = Vec::new();
    let mut regressions = Vec::new();
    for (prefix, group, count) in GROUPS {
        let mut passed = (0, 0);
        for case in cases.iter().filter(|case| case.id.starts_with(prefix)) {
            let legacy = score(Reader::Legacy, case);
            let syntax_tree = score(Reader::TreeSitter, case);
            let legacy_ok = legacy.as_ref().is_ok_and(|actual| *actual == case.expected);
            let new_ok = syntax_tree
                .as_ref()
                .is_ok_and(|actual| *actual == case.expected);
            passed.0 += usize::from(legacy_ok);
            passed.1 += usize::from(new_ok);
            if !legacy_ok {
                legacy_misses.push(case.id);
            }
            if !new_ok {
                new_misses.push(format!(
                    "{} expected {:?}, got {:?}",
                    case.id, case.expected, syntax_tree
                ));
                if legacy_ok {
                    regressions.push(case.id);
                }
            }
        }
        totals.0 += passed.0;
        totals.1 += passed.1;
        println!(
            "{group}: legacy {}/{count}, tree-sitter {}/{count}",
            passed.0, passed.1
        );
    }
    println!(
        "total: legacy {}/{}, tree-sitter {}/{}",
        totals.0,
        cases.len(),
        totals.1,
        cases.len()
    );
    println!("legacy misses: {legacy_misses:?}");
    println!("tree-sitter misses: {new_misses:?}");
    assert!(
        regressions.is_empty() && new_misses.is_empty(),
        "regressions: {regressions:?}\nmisses:\n{}",
        new_misses.join("\n")
    );
}

#[test]
fn variable_batches_locate_references_and_errors_in_multiline_literals() {
    let sql = "CREATE PROC dbo.Example AS
DECLARE @s nvarchar(max) = N'SELECT id
FROM dbo.Goods;
UPDATE dbo.Bad SET qty= WHERE id=4;';
EXEC(@s);";
    let (facts, _) = Reader::TreeSitter.extract(sql).unwrap();
    let proc = &facts.procedures[0];
    assert_eq!(proc.gaps.iter().map(|g| g.line).collect::<Vec<_>>(), [4]);
    assert_eq!(proc.executions.len(), 1);
    assert_eq!(proc.executions[0].line, 5);
    assert!(proc.executions[0].sources.contains(&3));
}

#[test]
fn bracketed_dots_keep_identifier_boundaries() {
    let sql = "CREATE TABLE [dbo.Stock] (id int);\nGO\nCREATE TABLE dbo.Stock(id int);\nGO\nCREATE PROC dbo.Lookup AS SELECT id FROM [dbo.Stock];";
    let (facts, _) = Reader::TreeSitter.extract(sql).unwrap();
    assert_ne!(facts.tables[0].0, facts.tables[1].0);
    assert_eq!(facts.procedures[0].accesses[0].table, facts.tables[0].0);
}

#[test]
fn non_updatable_ctes_do_not_certify_a_write() {
    for projected in ["DISTINCT id", "COUNT(*) AS total"] {
        let sql = format!(
            "CREATE PROC dbo.Test AS WITH q AS (SELECT {projected} FROM dbo.Stock) DELETE FROM q;"
        );
        let (facts, _) = Reader::TreeSitter.extract(&sql).unwrap();
        let proc = &facts.procedures[0];
        assert_eq!(proc.gaps.len(), 1, "{proc:?}");
        assert_eq!(proc.accesses.len(), 1);
        assert_eq!(proc.accesses[0].operation, Operation::Select);
    }
}

#[test]
fn alias_resolution_stays_inside_the_statement_and_query_block() {
    let sql = "CREATE PROCEDURE dbo.Test AS
        SELECT id FROM sales.Red x;
        UPDATE x SET qty=4 FROM sales.Blue x
        WHERE EXISTS (SELECT 1 FROM sales.Green x WHERE x.id=10);";
    let (facts, _) = Reader::TreeSitter.extract(sql).unwrap();
    let edges: Vec<_> = facts.procedures[0]
        .accesses
        .iter()
        .map(|a| (a.line, verb(a.operation), a.table.as_str()))
        .collect();
    assert_eq!(
        edges,
        [
            (2, "SELECT", "sales.Red"),
            (3, "UPDATE", "sales.Blue"),
            (4, "SELECT", "sales.Green")
        ]
    );
}

#[test]
fn a_join_cte_has_physical_sources_and_no_unique_write_target() {
    for (action, expected_gaps) in [("SELECT id FROM q", 0), ("UPDATE q SET id=1", 1)] {
        let sql = format!(
            "CREATE PROC dbo.Test AS
            WITH q AS (SELECT a.id FROM sales.A a JOIN sales.B b ON a.id=b.id)
            {action};
            SELECT id FROM sales.q;"
        );
        let (facts, _) = Reader::TreeSitter.extract(&sql).unwrap();
        let proc = &facts.procedures[0];
        let reads: Vec<_> = proc
            .accesses
            .iter()
            .map(|a| (verb(a.operation), a.table.as_str()))
            .collect();
        assert_eq!(
            reads,
            [
                ("SELECT", "sales.A"),
                ("SELECT", "sales.B"),
                ("SELECT", "sales.q")
            ]
        );
        assert_eq!(proc.gaps.len(), expected_gaps);
    }
}

#[test]
fn recovery_is_local_and_keeps_original_locations() {
    let sql = "CREATE PROC dbo.Example AS BEGIN
SELECT id FROM dbo.Alpha;
SELECT * FROM ;
UPDATE dbo.Beta SET qty=1;
UPDATE dbo.Broken SET qty= WHERE id=2;
SELECT * FROM dbo.LastOne;
END;";
    let (facts, _) = Reader::TreeSitter.extract(sql).unwrap();
    let proc = &facts.procedures[0];
    let valid: Vec<_> = proc
        .accesses
        .iter()
        .map(|a| (a.table.as_str(), a.line))
        .collect();
    assert_eq!(
        valid,
        [("dbo.Alpha", 2), ("dbo.Beta", 4), ("dbo.LastOne", 6)]
    );
    assert_eq!(proc.gaps.iter().map(|g| g.line).collect::<Vec<_>>(), [3, 5]);
}

#[test]
fn checker_adds_diagnostics_without_reclassifying_every_query() {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_mssql::LANGUAGE.into())
        .unwrap();
    let mut tree_errors = 0;
    for invalid in [
        "SELECT FROM dbo.Broken;",
        "UPDATE dbo.Target SET quantity = WHERE id=2;",
        "EXEC dbo.Save;",
        "SELECT COALESCE(11);",
    ] {
        let sql = format!("CREATE PROC dbo.P AS {invalid}");
        let tree = parser.parse(&sql, None).unwrap();
        tree_errors += usize::from(tree.root_node().has_error());
        assert!(
            !tree_check::inspect(&tree, sql.as_bytes()).ok(),
            "{invalid}"
        );
    }
    assert_eq!(tree_errors, 2);
    assert_eq!(
        tree_sitter::Language::from(tree_sitter_mssql::LANGUAGE).abi_version(),
        15
    );
}

#[test]
fn reassembled_sql_keeps_call_and_source_lines_and_hides_unknown_fragments() {
    let sql = "CREATE PROC dbo.Test @part nvarchar(50) AS
EXEC(N'SELECT N''한글'';
    SELECT * FROM dbo.Known;
    SELECT * FROM ;
    DELETE TOP(1) FROM dbo.Archive;');
EXEC(N'SELECT * FROM [dbo].[Stock]' + @part);
EXEC(N'SELECT id FROM dbo.Remote') AT RemoteServer;";
    let (facts, _) = Reader::TreeSitter.extract(sql).unwrap();
    let proc = &facts.procedures[0];
    for (target, origin) in [("dbo.Known", 3), ("dbo.Archive", 5)] {
        assert!(
            proc.executions.iter().any(|e| e.dynamic
                && e.target.as_deref() == Some(target)
                && e.line == 2
                && e.sources.contains(&origin)),
            "{proc:?}"
        );
    }
    assert!(proc.gaps.iter().any(|g| g.line == 4), "{proc:?}");
    assert!(proc.gaps.iter().any(|g| g.line == 7));
    assert!(
        proc.executions
            .iter()
            .any(|e| e.line == 6 && e.target.is_none())
    );
    let cached = serde_json::to_string(&facts).unwrap();
    for forbidden in ["dbo.Stock", "dbo.Remote", "__dm_unknown", "한글"] {
        assert!(!cached.contains(forbidden));
    }
}

#[test]
fn fixture_sql_has_valid_syntax_trees() {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_mssql::LANGUAGE.into())
        .unwrap();
    let mut misses = Vec::new();
    for case in cases() {
        let tree = parser.parse(case.sql, None).expect("fixture syntax tree");
        let report = tree_check::inspect(&tree, case.sql.as_bytes());
        if !report.ok() {
            misses.push(format!("{}: {report:?}", case.id));
        }
    }
    assert!(
        misses.is_empty(),
        "syntax check misses:\n{}",
        misses.join("\n")
    );
}

#[cfg(not(debug_assertions))]
mod timing {
    use std::{
        env,
        hint::black_box,
        time::{Duration, Instant},
    };

    use super::*;

    const WARMUPS: usize = 2;
    const SAMPLES: usize = 14;
    const BUNDLE_BYTES: usize = 5_394;
    const BIG_BYTES: usize = 109_534;
    const JOIN_COUNT: usize = 1_500;

    fn bundle() -> Vec<String> {
        let mut inputs: Vec<_> = cases()
            .into_iter()
            .take(35)
            .map(|case| {
                let body = case.sql.replacen(
                    " AS ",
                    " AS\nBEGIN\nSET NOCOUNT ON;\nDECLARE @audit int=0;\n",
                    1,
                );
                format!("{body}\nEND;\n")
            })
            .collect();
        assert_eq!(inputs.len(), 35);
        let bytes: usize = inputs.iter().map(String::len).sum();
        let padding = BUNDLE_BYTES - bytes;
        // A few spaces per input keep the byte count exact on LF and CRLF hosts.
        let count = inputs.len();
        for (index, input) in inputs.iter_mut().enumerate() {
            input.extend(std::iter::repeat_n(
                ' ',
                padding / count + usize::from(index < padding % count),
            ));
        }
        assert_eq!(inputs.iter().map(String::len).sum::<usize>(), BUNDLE_BYTES);
        inputs
    }

    fn big_query() -> String {
        let mut sql = String::from("CREATE PROCEDURE dbo.LargeBatch AS\nBEGIN\n");
        for index in 0..JOIN_COUNT {
            let id = if index < 12 {
                '1'.to_string()
            } else {
                "10".to_owned()
            };
            sql.push_str("SELECT s.id FROM dbo.Stock s JOIN dbo.Bin b ON s.bin=b.id WHERE s.id=");
            sql.push_str(&id);
            sql.push_str(";\n");
        }
        sql.push_str("END;\n");
        assert_eq!(sql.len(), BIG_BYTES);
        sql
    }

    fn original_big_query() -> String {
        let statement =
            "SELECT a.id FROM dbo.Items a JOIN dbo.Stock b ON a.id=b.id WHERE a.id=1;\n";
        let sql = format!(
            "CREATE PROC dbo.Bulk AS BEGIN\n{}END;",
            statement.repeat(JOIN_COUNT)
        );
        assert_eq!(sql.len(), BIG_BYTES);
        sql
    }

    fn check_big(reader: Reader, sql: &str, procedure: &str, tables: [&str; 2], first_line: usize) {
        let (facts, _) = reader.extract(sql).expect("large query fact extraction");
        assert_eq!(facts.procedures.len(), 1);
        let proc = &facts.procedures[0];
        assert_eq!(proc.name, procedure);
        assert_eq!(proc.accesses.len(), JOIN_COUNT * 2);
        for name in tables {
            let lines: BTreeSet<_> = proc
                .accesses
                .iter()
                .filter(|access| access.table == name && access.operation == Operation::Select)
                .map(|access| access.line)
                .collect();
            assert_eq!(lines, (first_line..first_line + JOIN_COUNT).collect());
        }
        assert!(proc.executions.is_empty() && proc.gaps.is_empty());
    }

    fn sample(reader: Reader, inputs: &[String]) -> Duration {
        let started = Instant::now();
        for input in inputs {
            black_box(
                reader
                    .extract(black_box(input.as_str()))
                    .expect("benchmark extraction"),
            );
        }
        started.elapsed()
    }

    fn median(reader: Reader, inputs: &[String]) -> Duration {
        for _ in 0..WARMUPS {
            black_box(sample(reader, inputs));
        }
        let mut samples = [Duration::ZERO; SAMPLES];
        for sample_time in &mut samples {
            *sample_time = sample(reader, inputs);
        }
        samples.sort_unstable();
        (samples[SAMPLES / 2 - 1] + samples[SAMPLES / 2]) / 2
    }

    #[test]
    #[ignore = "manual release benchmark using DOMINOMAP_BENCH"]
    fn benchmark() {
        let reader = match env::var("DOMINOMAP_BENCH").as_deref() {
            Ok("legacy") => Reader::Legacy,
            Ok("tree-sitter") => Reader::TreeSitter,
            _ => panic!("set DOMINOMAP_BENCH to legacy or tree-sitter"),
        };
        let bundle = bundle();
        let big = big_query();
        let a = median(reader, &bundle);
        let b = median(reader, std::slice::from_ref(&big));
        check_big(reader, &big, "dbo.LargeBatch", ["dbo.Bin", "dbo.Stock"], 3);
        println!(
            "{reader:?} synthetic median over {SAMPLES} samples after {WARMUPS} warmups: \
             {BUNDLE_BYTES} bytes across 35 cases {:.3} ms, \
             {BIG_BYTES} bytes with {JOIN_COUNT} joins {:.3} ms",
            a.as_secs_f64() * 1_000.,
            b.as_secs_f64() * 1_000.
        );
        let original_bundle: Vec<_> = recovered::recovered()
            .into_iter()
            .take(35)
            .map(|case| case.sql)
            .collect();
        assert_eq!(original_bundle.len(), 35);
        assert_eq!(
            original_bundle.iter().map(String::len).sum::<usize>(),
            BUNDLE_BYTES
        );
        let original_big = original_big_query();
        let a = median(reader, &original_bundle);
        let b = median(reader, std::slice::from_ref(&original_big));
        check_big(
            reader,
            &original_big,
            "dbo.Bulk",
            ["dbo.Items", "dbo.Stock"],
            2,
        );
        println!(
            "{reader:?} original median over {SAMPLES} samples after {WARMUPS} warmups: \
             {BUNDLE_BYTES} bytes across 35 cases {:.3} ms, \
             {BIG_BYTES} bytes with {JOIN_COUNT} joins {:.3} ms",
            a.as_secs_f64() * 1_000.,
            b.as_secs_f64() * 1_000.
        );
    }
}
