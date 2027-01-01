use std::{cell::RefCell, collections::HashMap};

use tree_sitter::Node;

use super::{children, describe};

/// The skip guards of each block, read once for all the occurrences inside it.
/// Keyed by node, so use one value for one syntax tree.
#[derive(Default)]
pub(super) struct Blocks(RefCell<HashMap<usize, Block>>);

// Guards in source order, and for each statement the range of them it follows.
struct Block {
    guards: Vec<String>,
    seen: HashMap<usize, (usize, usize)>,
}

impl Block {
    fn read(block: Node<'_>, source: &str) -> Self {
        let mut guards = Vec::new();
        let mut seen = HashMap::new();
        // A label can be reached without passing the guards above it.
        let mut from = 0;
        for statement in block.named_children(&mut block.walk()) {
            seen.insert(statement.id(), (from, guards.len()));
            if statement.kind() == "labeled_statement" {
                from = guards.len();
            } else if let Some(guard) = skip_guard(statement, source) {
                guards.push(guard);
            }
        }
        Self { guards, seen }
    }
}

/// Record the source conditions around an occurrence without evaluating them.
pub(super) fn conditions(mut node: Node<'_>, source: &str, blocks: &Blocks) -> Vec<String> {
    let mut evidence = Vec::new();
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "method_declaration"
            | "constructor_declaration"
            | "accessor_declaration"
            | "local_function_statement"
            | "anonymous_method_expression"
            | "lambda_expression" => break,
            "if_statement" | "conditional_expression" => {
                if let Some(condition) = parent.child_by_field_name("condition") {
                    let prefix = if parent.child_by_field_name("consequence") == Some(node) {
                        Some("if")
                    } else if parent.child_by_field_name("alternative") == Some(node) {
                        Some("else of")
                    } else {
                        None
                    };
                    if let Some(prefix) = prefix {
                        evidence.push(format!(
                            "{prefix} {} at line {}",
                            describe(condition, source),
                            line(condition)
                        ));
                    }
                }
            }
            "binary_expression" if parent.child_by_field_name("right") == Some(node) => {
                if let (Some(left), Some(operator)) = (
                    parent.child_by_field_name("left"),
                    parent.child_by_field_name("operator"),
                ) {
                    let prefix = match operator.kind() {
                        "&&" => Some("right of && if"),
                        "||" => Some("right of || unless"),
                        _ => None,
                    };
                    if let Some(prefix) = prefix {
                        evidence.push(format!(
                            "{prefix} {} at line {}",
                            describe(left, source),
                            line(left)
                        ));
                    }
                }
            }
            "block" if node.kind() != "labeled_statement" => {
                let mut blocks = blocks.0.borrow_mut();
                let block = blocks
                    .entry(parent.id())
                    .or_insert_with(|| Block::read(parent, source));
                let (from, to) = block.seen[&node.id()];
                // Nearest first. The whole list is reversed below.
                evidence.extend(block.guards[from..to].iter().rev().cloned());
            }
            _ => {}
        }
        node = parent;
    }
    evidence.reverse();
    evidence
}

fn line(node: Node<'_>) -> usize {
    node.start_position().row + 1
}

fn skip_guard(statement: Node<'_>, source: &str) -> Option<String> {
    if statement.kind() != "if_statement" {
        return None;
    }
    let condition = statement.child_by_field_name("condition")?;
    let then_exit = statement.child_by_field_name("consequence").and_then(exit);
    let else_exit = statement.child_by_field_name("alternative").and_then(exit);
    let (prefix, (action, exit_line)) = match (then_exit, else_exit) {
        (Some(exit), None) => ("skip if", exit),
        (None, Some(exit)) => ("skip unless", exit),
        _ => return None,
    };
    Some(format!(
        "{prefix} {} at line {} ({action} at line {exit_line})",
        describe(condition, source),
        line(condition)
    ))
}

// Look through branch braces for a direct exit. An exit nested in another
// conditional or loop requires more control-flow information.
fn exit(node: Node<'_>) -> Option<(&'static str, usize)> {
    let action = match node.kind() {
        "return_statement" => "return",
        "throw_statement" => "throw",
        "continue_statement" => "continue",
        "break_statement" => "break",
        "block" => {
            return children(node)
                .filter(|child| !child.is_extra())
                .last()
                .and_then(exit);
        }
        _ => return None,
    };
    Some((action, line(node)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tree_sitter::Parser;

    fn invocation<'a>(node: Node<'a>, source: &str, name: &str) -> Option<Node<'a>> {
        if node.kind() == "invocation_expression"
            && node
                .child_by_field_name("function")
                .is_some_and(|f| f.utf8_text(source.as_bytes()) == Ok(name))
        {
            return Some(node);
        }
        children(node).find_map(|child| invocation(child, source, name))
    }

    // Reading the earlier statements again for each call took minutes at this size.
    #[test]
    fn a_long_block_is_read_once() {
        let calls: String = (0..8000).map(|i| format!("Add(item{i});\n")).collect();
        let source = format!("class Big {{ void Fill() {{\n{calls}}} }}");
        let mut types = crate::csharp::Types::new();
        let start = std::time::Instant::now();
        crate::csharp::extract("Big.cs", &source, &mut types).unwrap();
        assert_eq!(types["Big"].methods[0].calls.len(), 8000);
        assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
    }

    #[test]
    fn records_local_branch_and_early_exit_evidence_in_source_order() {
        let source = r#"class Pane {
    void Send() {
        if (done) return;
        foreach (var order in orders) {
            if (duplicate) {
                continue;
            }
            if (ready && Check()) {
                Publish();
            } else {
                Queue();
            }
            Refresh();
        }
        Close();
    }
}"#;
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_c_sharp::LANGUAGE.into())
            .unwrap();
        let tree = parser.parse(source, None).unwrap();
        assert!(!tree.root_node().has_error());
        let blocks = Blocks::default();
        let at = |name| {
            let node = invocation(tree.root_node(), source, name).unwrap();
            conditions(node, source, &blocks)
        };
        assert_eq!(
            &at("Check")[..],
            [
                "skip if done at line 3 (return at line 3)",
                "skip if duplicate at line 5 (continue at line 6)",
                "right of && if ready at line 8",
            ]
        );
        assert!(at("Publish")[2].starts_with("if "));
        assert!(at("Queue")[2].starts_with("else of "));
        assert_eq!(at("Refresh"), at("Check")[..2]);
        assert_eq!(at("Close"), at("Check")[..1]);
    }
}
