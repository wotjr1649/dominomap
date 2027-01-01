use tree_sitter::Node;

use super::{children, describe};

/// Record the source conditions around an occurrence without evaluating them.
pub(super) fn conditions(mut node: Node<'_>, source: &str) -> Vec<String> {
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
                let mut sibling = node.prev_named_sibling();
                while let Some(previous) = sibling {
                    if previous.kind() == "labeled_statement" {
                        break;
                    }
                    if let Some(guard) = skip_guard(previous, source) {
                        evidence.push(guard);
                    }
                    sibling = previous.prev_named_sibling();
                }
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
        let at = |name| conditions(invocation(tree.root_node(), source, name).unwrap(), source);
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
