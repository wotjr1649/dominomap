use tree_sitter::Node;

use crate::search::{Kind, Span};

use super::{child, field, text};

pub(super) fn spans(root: Node<'_>, source: &str) -> Vec<Span> {
    let mut result = Vec::new();
    let mut cursor = root.walk();
    loop {
        if let Some(span) = span(cursor.node(), source) {
            result.push(span);
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return result;
            }
        }
    }
}

fn span(node: Node<'_>, source: &str) -> Option<Span> {
    let (item, kind, trim) = match node.kind() {
        "comment" => (node, Kind::Comment, 0),
        "assignment_expression" if field(node, "operator", source) == "=" => {
            let left = node.child_by_field_name("left")?;
            let member = if left.kind() == "member_access_expression" {
                field(left, "name", source)
            } else if left.kind() == "identifier"
                && node
                    .parent()
                    .is_some_and(|p| p.kind() == "initializer_expression")
            {
                text(left, source)
            } else {
                return None;
            };
            if !matches!(member, "Text" | "Caption") {
                return None;
            }
            let value = node.child_by_field_name("right")?;
            if value.kind() != "string_literal" || child(value, "escape_sequence").is_some() {
                return None;
            }
            (value, Kind::Label, 1)
        }
        "class_declaration"
        | "interface_declaration"
        | "struct_declaration"
        | "record_declaration"
        | "enum_declaration"
        | "enum_member_declaration"
        | "delegate_declaration"
        | "namespace_declaration"
        | "file_scoped_namespace_declaration"
        | "method_declaration"
        | "constructor_declaration"
        | "local_function_statement"
        | "property_declaration"
        | "event_declaration"
        | "variable_declarator"
        | "parameter"
        | "type_parameter" => (node.child_by_field_name("name")?, Kind::Name, 0),
        _ => return None,
    };
    let start = item.start_byte() + trim;
    let end = item.end_byte().saturating_sub(trim);
    (start < end).then(|| Span::new(kind, start, end, item.start_position().row + 1))
}

#[cfg(test)]
mod tests {
    use crate::csharp::{Types, extract};

    use super::*;

    #[test]
    fn finds_declared_names_labels_and_real_comments() -> anyhow::Result<()> {
        let source = r#"class ParcelBoard {
    string reference = "// 배송 확인";
    public int DueDate { get; set; }
    void Deliver() {
        this.banner.Text = "배송 확인";
        var item = new Card { Caption = "배송 준비" };
        /* 배송 보류
           배송 승인 */
    }
}"#;
        let spans = extract("ParcelBoard.cs", source, &mut Types::new())?;
        let observed: Vec<_> = spans
            .iter()
            .map(|span| (span.kind, &source[span.start..span.end], span.line))
            .collect();
        assert!(observed.contains(&(Kind::Name, "ParcelBoard", 1)));
        assert!(observed.contains(&(Kind::Name, "reference", 2)));
        assert!(observed.contains(&(Kind::Name, "DueDate", 3)));
        assert!(observed.contains(&(Kind::Name, "Deliver", 4)));
        assert!(observed.contains(&(Kind::Label, "배송 확인", 5)));
        assert!(observed.contains(&(Kind::Label, "배송 준비", 6)));
        assert!(observed.contains(&(Kind::Comment, "/* 배송 보류\n           배송 승인 */", 7)));
        assert!(
            !observed
                .iter()
                .any(|(_, text, line)| *line == 2 && text.contains("배송 확인"))
        );
        Ok(())
    }
}
