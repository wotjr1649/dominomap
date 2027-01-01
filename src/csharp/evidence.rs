use super::{Node, argument_value, text};

// Render syntax from tokens, never by splicing unparsed source between nodes.
// A simple column name in an indexer is evidence. Ordinary values are not.
pub(super) fn describe(node: Node<'_>, source: &str) -> String {
    match node.kind() {
        "comment" | "preproc_directive" => return String::new(),
        "integer_literal" | "real_literal" => return "<number>".into(),
        "string_literal" if is_key(node) => {
            let key = text(node, source).trim_matches('"');
            if identifier(key) {
                return key.into();
            }
            return "<string>".into();
        }
        "interpolated_string_expression" | "character_literal" => return "<string>".into(),
        kind if kind.contains("string") && kind != "string" => return "<string>".into(),
        "identifier" | "predefined_type" | "boolean_literal" | "null_literal" => {
            return text(node, source).into();
        }
        "lambda_expression" | "anonymous_method_expression" => return "<function>".into(),
        "initializer_expression" => return "{...}".into(),
        _ if !node.is_named() => return node.kind().into(),
        _ => {}
    }
    let mut result = String::new();
    let mut cursor = node.walk();
    for part in node.children(&mut cursor).filter(|part| !part.is_extra()) {
        let token = describe(part, source);
        if token.is_empty() {
            continue;
        }
        let binary = node.kind() == "binary_expression" && !part.is_named();
        if binary
            || (result.ends_with('>') && token.starts_with('<'))
            || (result.ends_with(char::is_alphanumeric) && token.starts_with(char::is_alphanumeric))
        {
            result.push(' ');
        }
        result.push_str(&token);
        if binary || token == "," || token == "new" {
            result.push(' ');
        }
    }
    result
}

fn identifier(name: &str) -> bool {
    name.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

pub(super) fn binding_name(arg: Node<'_>, source: &str, parameter: bool) -> Option<String> {
    let value = argument_value(arg)?;
    if value.kind() != "string_literal" {
        return None;
    }
    let name = text(value, source).strip_prefix('"')?.strip_suffix('"')?;
    let key = if parameter {
        name.strip_prefix('@')?
    } else {
        name
    };
    identifier(key).then(|| name.to_owned())
}

fn is_key(node: Node<'_>) -> bool {
    node.parent()
        .filter(|arg| arg.kind() == "argument")
        .and_then(|arg| arg.parent())
        .is_some_and(|args| args.kind() == "bracketed_argument_list")
}

pub(super) fn result_target(node: Node<'_>, source: &str) -> Option<String> {
    let parent = node.parent()?;
    match parent.kind() {
        "variable_declarator" => parent
            .child_by_field_name("name")
            .map(|n| describe(n, source)),
        "assignment_expression" if parent.child_by_field_name("right") == Some(node) => parent
            .child_by_field_name("left")
            .map(|n| describe(n, source)),
        "return_statement" => Some("return".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{child, children};
    use super::*;
    use tree_sitter::Parser;

    #[test]
    fn keeps_column_names_and_masks_values_in_nested_syntax() {
        let src = r#"class Test { void Run() {
            Send(row["ParcelId"], row["not a column"], -1234, $"masked{key}", /* private */ Mode.Fast, @"plain", null);
        } }"#;
        let mut p = Parser::new();
        p.set_language(&tree_sitter_c_sharp::LANGUAGE.into())
            .unwrap();
        let t = p.parse(src, None).unwrap();
        let class = child(t.root_node(), "class_declaration").unwrap();
        let mut node = class;
        while node.kind() != "invocation_expression" {
            node = children(node)
                .find(|c| c.child_count() > 0 && c.kind() != "parameter_list")
                .unwrap();
        }
        assert_eq!(
            describe(node, src),
            "Send(row[ParcelId], row[<string>], -<number>, <string>, Mode.Fast, <string>, null)"
        );
    }
}
