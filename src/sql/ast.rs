//! The Tree-sitter SQL reader. Syntax trees are short-lived. Only shared facts
//! and searchable ranges cross the boundary to the index.
use std::{collections::BTreeMap, ops::Range};

use anyhow::{Context, Result};
use tree_check::{DynamicSql, DynamicSqlKind};
use tree_sitter::{Node, Parser, Point, Tree};

use super::{
    Execution, Gap, Kind, Procedure, Span, SqlFacts, dynamic, header_comments, relations, tokenize,
};

const MAX_NESTING: usize = 8;

pub(super) fn identifier(node: Node<'_>, source: &str) -> String {
    let raw = &source[node.byte_range()];
    if let Some(inner) = raw.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        super::part(&inner.replace("]]", "]"))
    } else if let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        super::part(&inner.replace("\"\"", "\""))
    } else {
        raw.to_owned()
    }
}

pub(super) fn object_name(node: Node<'_>, source: &str) -> Option<String> {
    let leaf = identifier(node.child_by_field_name("name")?, source);
    if leaf.starts_with(['@', '#']) || leaf.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for field in ["server", "database", "schema"] {
        if let Some(part) = node.child_by_field_name(field) {
            parts.push(identifier(part, source));
        } else if !parts.is_empty() {
            parts.push(String::new());
        }
    }
    parts.push(leaf);
    Some(parts.join("."))
}

fn children(node: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    (0..node.named_child_count()).filter_map(move |i| node.named_child(i as u32))
}

pub(super) fn extract(source: &str) -> Result<(SqlFacts, Vec<Span>)> {
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_mssql::LANGUAGE.into())?;
    let whole = parser
        .parse(source, None)
        .context("T-SQL parser returned no tree")?;
    // Recovery can run past GO and swallow the next batch, so read the batches
    // of a damaged file one at a time.
    let trees = if whole.root_node().has_error() {
        batches(&mut parser, source)?
    } else {
        vec![whole]
    };
    // The same parser reads dynamic batches from their beginning.
    parser.set_included_ranges(&[])?;
    let mut facts = SqlFacts::default();
    let mut spans = Vec::new();
    if source.contains("--") || source.contains("/*") {
        tokenize(source, Some(&mut spans));
    }
    for tree in &trees {
        declarations(&mut parser, source, tree, &mut facts, &mut spans);
    }
    Ok((facts, spans))
}

// Parse each GO batch alone. Positions stay relative to the whole file.
fn batches(parser: &mut Parser, source: &str) -> Result<Vec<Tree>> {
    let tokens = super::tokens(source);
    let mut ends = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        if super::batch_separator(&tokens, i) {
            let start = source[..token.offset].rfind('\n').map_or(0, |at| at + 1);
            let next = source[token.offset..]
                .find('\n')
                .map_or(source.len(), |at| token.offset + at + 1);
            ends.push((start, next));
        }
    }
    ends.push((source.len(), source.len()));
    let lines: Vec<usize> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    let point = |byte: usize| {
        let row = lines.partition_point(|&line| line <= byte) - 1;
        Point::new(row, byte - lines[row])
    };
    let mut trees = Vec::new();
    let mut start = 0;
    for (end, next) in ends {
        if !source[start..end].trim().is_empty() {
            parser.set_included_ranges(&[tree_sitter::Range {
                start_byte: start,
                end_byte: end,
                start_point: point(start),
                end_point: point(end),
            }])?;
            trees.push(
                parser
                    .parse(source, None)
                    .context("T-SQL parser returned no tree")?,
            );
        }
        start = next;
    }
    Ok(trees)
}

fn declarations(
    parser: &mut Parser,
    source: &str,
    tree: &Tree,
    facts: &mut SqlFacts,
    spans: &mut [Span],
) {
    let mut damaged = Vec::new();
    errors(tree.root_node(), &mut damaged);
    let payloads = tree_check::dynamic_sql(tree, source.as_bytes());
    let first = facts.procedures.len();
    let mut literals = Vec::new();
    for batch in children(tree.root_node()).filter(|n| n.kind() == "batch") {
        for declaration in children(batch).flat_map(children) {
            if !matches!(
                declaration.kind(),
                "create_table"
                    | "create_view"
                    | "alter_view"
                    | "create_procedure"
                    | "alter_procedure"
            ) {
                continue;
            }
            let Some(name) = declaration
                .child_by_field_name("name")
                .and_then(|n| object_name(n, source))
            else {
                continue;
            };
            let line = declaration.start_position().row + 1;
            if declaration.kind() == "create_table" {
                // A damaged column list still names the table.
                facts.tables.push((name, line));
                continue;
            }
            if matches!(declaration.kind(), "create_view" | "alter_view") {
                facts.views.push((name, line));
                continue;
            }
            let mut proc = Procedure {
                name,
                line,
                ..Procedure::default()
            };
            if let Some(body) = declaration.child_by_field_name("body") {
                header_comments(source, spans, declaration.start_byte(), body.start_byte());
                analyze(
                    parser,
                    source,
                    body,
                    &payloads,
                    (0, None),
                    &mut proc,
                    &mut literals,
                );
            } else {
                proc.gaps.push(Gap {
                    line,
                    reason: "Missing SQL procedure body".into(),
                });
            }
            facts.procedures.push(proc);
        }
    }
    for node in damaged {
        let gap = syntax_gap(source, node);
        // A procedure body runs to the end of its batch.
        for proc in &mut facts.procedures[first..] {
            if gap.line >= proc.line {
                push_gap(&mut proc.gaps, gap.clone());
            }
        }
        push_gap(&mut facts.gaps, gap);
    }
    // A line already unread is not counted again.
    for gap in literals {
        push_gap(&mut facts.gaps, gap);
    }
}

fn push_gap(gaps: &mut Vec<Gap>, gap: Gap) {
    if !gaps.iter().any(|known| known.line == gap.line) {
        gaps.push(gap);
    }
}

fn syntax_gap(src: &str, problem: Node<'_>) -> Gap {
    Gap {
        line: problem.start_position().row + 1,
        reason: format!(
            "SQL syntax error at column {}",
            problem.start_byte() - src[..problem.start_byte()].rfind('\n').map_or(0, |i| i + 1) + 1
        ),
    }
}

// The outermost unread nodes.
fn errors<'a>(node: Node<'a>, found: &mut Vec<Node<'a>>) {
    if node.is_error() || node.is_missing() {
        found.push(node);
        return;
    }
    let mut cursor = node.walk();
    for child in node
        .children(&mut cursor)
        .filter(|n| n.has_error() || n.is_missing())
    {
        errors(child, found);
    }
}

#[derive(Default)]
struct Statements {
    // Byte ranges let the flow reader distinguish execution from literal data.
    batches: BTreeMap<usize, usize>,
    invalid: Vec<Range<usize>>,
}

impl Statements {
    fn error(&mut self, src: &str, node: Node<'_>, proc: &mut Procedure) {
        let problem = first_error(node).unwrap_or(node);
        self.invalid.push(node.byte_range());
        push_gap(&mut proc.gaps, syntax_gap(src, problem));
    }

    fn visit(&mut self, src: &str, node: Node<'_>, proc: &mut Procedure) {
        if node.is_error() || node.is_missing() {
            self.error(src, node, proc);
            return;
        }
        if node.kind() == "statement" {
            // Recovery can attach an ERROR as the next sibling, outside the
            // statement. Do not accept the recovered prefix as a valid write.
            if let Some(bad) = node.next_named_sibling().filter(|n| n.is_error())
                && !src[node.end_byte()..bad.start_byte()].contains(';')
            {
                self.invalid.push(node.byte_range());
                self.error(src, bad, proc);
                return;
            }
            let container = children(node).any(|n| {
                matches!(
                    n.kind(),
                    "if_statement" | "while_statement" | "try_catch_statement"
                )
            });
            if node.has_error() && !container {
                self.error(src, node, proc);
                return;
            }
            if !node.has_error() {
                relations::statement(node, src, proc);
            }
            // All subqueries and CTEs belong to the statement resolver.
            // Only independent control-flow children have their own scopes.
            for child in children(node) {
                match child.kind() {
                    "execute_statement" => self.execution(src, child, proc),
                    "insert" => {
                        for exec in children(child).filter(|n| n.kind() == "execute_statement") {
                            self.execution(src, exec, proc);
                        }
                    }
                    _ if container => self.visit(src, child, proc),
                    _ => {}
                }
            }
            return;
        }
        for child in children(node) {
            self.visit(src, child, proc);
        }
    }

    fn execution(&mut self, src: &str, node: Node<'_>, proc: &mut Procedure) {
        let line = node.start_position().row + 1;
        if children(node).any(|n| n.kind() == "keyword_at") {
            proc.gaps.push(Gap {
                line,
                reason: "Remote SQL execution is outside the source index".into(),
            });
        } else if let Some(name) = node
            .child_by_field_name("procedure")
            .and_then(|n| object_name(n, src))
            && !matches!(
                name.to_ascii_lowercase().as_str(),
                "sys.sp_executesql" | "sp_executesql"
            )
        {
            proc.executions.push(Execution {
                line,
                target: Some(name),
                operation: None,
                sources: vec![],
                dynamic: false,
            });
        } else {
            self.batches.insert(node.start_byte(), node.end_byte());
        }
    }
}

fn first_error(node: Node<'_>) -> Option<Node<'_>> {
    if node.is_error() || node.is_missing() {
        return Some(node);
    }
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .filter(|n| n.has_error() || n.is_missing())
        .find_map(first_error)
}

fn analyze(
    parser: &mut Parser,
    src: &str,
    body: Node<'_>,
    payloads: &[DynamicSql],
    // Nesting depth, and the placeholder an enclosing batch put in place of
    // text that is only known at run time.
    (depth, opaque): (usize, Option<&str>),
    proc: &mut Procedure,
    // Damaged SQL found inside literals, at lines of `src`.
    damaged: &mut Vec<Gap>,
) {
    let mut statements = Statements::default();
    statements.visit(src, body, proc);
    if statements.batches.is_empty() {
        return;
    }
    let mut tokens = tokenize(&src[body.byte_range()], None);
    let mut error = 0;
    for token in &mut tokens {
        token.line += body.start_position().row;
        token.offset += body.start_byte();
        while statements
            .invalid
            .get(error)
            .is_some_and(|r| r.end <= token.offset)
        {
            error += 1;
        }
        if matches!(&token.kind, Kind::Word(name) if name.eq_ignore_ascii_case("exec") || name.eq_ignore_ascii_case("execute"))
            && !statements.batches.contains_key(&token.offset)
        {
            token.kind = Kind::Boundary;
        }
        if statements
            .invalid
            .get(error)
            .is_some_and(|r| r.contains(&token.offset))
            && matches!(token.kind, Kind::Literal(_))
        {
            token.kind = Kind::Other;
        }
    }
    let mut gaps = Vec::new();
    let runs = dynamic::extract_with(&tokens, &mut |offset, text, site, out| {
        let Some(end) = statements.batches.get(&offset) else {
            return;
        };
        let first = payloads.partition_point(|p| p.literal.start < offset);
        let payload = payloads
            .get(first)
            .filter(|p| p.literal.end <= *end && p.kind != DynamicSqlKind::ExecConcat);
        let sql = payload
            .and_then(|p| std::str::from_utf8(&p.text).ok())
            .unwrap_or(&text.sql);
        // The text of a nested literal already holds the outer placeholder.
        let inherited = opaque.filter(|m| sql.contains(m));
        if depth >= MAX_NESTING
            || sql.trim() == dynamic::UNKNOWN.to_string()
            || inherited == Some(sql.trim())
        {
            out.push(site);
            return;
        }
        // A runtime fragment acts as a single opaque identifier. Never
        // publish that identifier, including when it supplies just a suffix.
        let runtime = inherited.is_some() || sql.contains(dynamic::UNKNOWN);
        let mut marker = String::from(inherited.unwrap_or("__dm_unknown__"));
        let mut projected = String::new();
        let batch = if sql.contains(dynamic::UNKNOWN) {
            while inherited.is_none() && sql.contains(&marker) {
                marker.push('_');
            }
            for ch in sql.chars() {
                if ch == dynamic::UNKNOWN {
                    if projected.ends_with([']', '"']) {
                        let close = projected.pop().unwrap();
                        projected.push_str(&marker);
                        projected.push(close);
                    } else {
                        projected.push_str(&marker);
                    }
                } else {
                    projected.push(ch);
                }
            }
            &projected
        } else {
            sql
        };
        let Some(tree) = parser.parse(batch, None) else {
            out.push(site);
            return;
        };
        let mut nested = Procedure::default();
        let mut unread = Vec::new();
        let inner = tree_check::dynamic_sql(&tree, batch.as_bytes());
        analyze(
            parser,
            batch,
            tree.root_node(),
            &inner,
            (depth + 1, runtime.then_some(marker.as_str())),
            &mut nested,
            &mut unread,
        );
        // A runtime fragment can make sound SQL look damaged here.
        if !runtime {
            let mut found = Vec::new();
            errors(tree.root_node(), &mut found);
            unread.extend(found.into_iter().map(|node| syntax_gap(batch, node)));
        }
        if nested.gaps.is_empty()
            && let Some(problem) = first_error(tree.root_node())
        {
            nested.gaps.push(syntax_gap(batch, problem));
        }
        // Unescaping doubled quotes does not add or remove line breaks.
        let literal_line = payload
            .and_then(|p| p.offsets.first())
            .map(|byte| site.line + src[offset..*byte].bytes().filter(|b| *b == b'\n').count());
        let original = |line: usize| {
            literal_line
                .map(|base| base + line - 1)
                .or_else(|| text.origins.get(line - 1).copied())
                .unwrap_or(site.line)
        };
        let known = |name: String| (!runtime || !name.contains(&marker)).then_some(name);
        let before = out.len();
        for access in nested.accesses {
            let mut edge = site.clone();
            edge.target = known(access.table);
            edge.operation = Some(access.operation);
            let location = original(access.line);
            if !edge.sources.contains(&location) {
                edge.sources.push(location);
            }
            out.push(edge);
        }
        for call in nested.executions {
            let mut edge = site.clone();
            edge.target = call.target.and_then(known);
            edge.operation = call.operation;
            for line in call.sources.into_iter().chain([call.line]) {
                let location = original(line);
                if !edge.sources.contains(&location) {
                    edge.sources.push(location);
                }
            }
            out.push(edge);
        }
        if out.len() == before && nested.gaps.is_empty() {
            out.push(site.clone());
        }
        let outer = |gap: Gap| Gap {
            line: original(gap.line),
            reason: format!("Dynamic SQL at line {} | {}", site.line, gap.reason),
        };
        gaps.extend(nested.gaps.into_iter().map(outer));
        damaged.extend(unread.into_iter().map(outer));
    });
    proc.executions.extend(runs);
    // Each state that reaches an execution reads the batch again.
    for gap in gaps {
        if !proc
            .gaps
            .iter()
            .any(|known| known.line == gap.line && known.reason == gap.reason)
        {
            proc.gaps.push(gap);
        }
    }
}
