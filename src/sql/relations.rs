use std::collections::BTreeMap;

use tree_sitter::Node;

use super::{
    Access, Gap, Operation, Procedure,
    ast::{identifier, object_name},
};

type Ctes = BTreeMap<String, Option<Target>>;

#[derive(Clone)]
struct Target {
    table: String,
    relation: Option<usize>,
}

fn children(node: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    (0..node.named_child_count()).filter_map(move |index| node.named_child(index as u32))
}

fn child<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    children(node).find(|part| part.kind() == kind)
}

fn physical(name: String, ctes: &Ctes, relation: Option<usize>) -> Option<Target> {
    ctes.get(&name.to_lowercase())
        .cloned()
        .unwrap_or(Some(Target {
            table: name,
            relation,
        }))
}

// Descend the source tree without collecting aliases hidden by a subquery.
fn sources<'a>(node: Node<'a>, output: &mut Vec<Node<'a>>) {
    match node.kind() {
        "relation"
            if node.child_by_field_name("alias").is_some() || child(node, "relation").is_none() =>
        {
            output.push(node)
        }
        "relation" | "from" | "join" | "cross_join" => {
            for part in children(node) {
                sources(part, output);
            }
        }
        _ => {}
    }
}

fn relation_table(node: Node<'_>, source: &str, ctes: &Ctes) -> Option<Target> {
    if let Some(reference) = child(node, "object_reference") {
        return physical(object_name(reference, source)?, ctes, Some(node.id()));
    }
    writable_query(child(node, "subquery")?, source, ctes)
}

// Only a plain single-source query supplies a writable target. Its reads
// are gathered separately, even if a write through the query is ambiguous.
fn writable_query(node: Node<'_>, source: &str, ctes: &Ctes) -> Option<Target> {
    if children(node).any(|part| {
        matches!(
            part.kind(),
            "set_operation" | "group_by" | "having" | "cte" | "window_clause"
        )
    }) {
        return None;
    }
    if node.kind() != "query_specification" {
        return writable_query(child(node, "query_specification")?, source, ctes);
    }
    // A single relation is insufficient for DISTINCT or computed projections.
    // Restrict writes to queries projecting only fields and wildcards.
    let select = child(node, "select")?;
    if child(select, "keyword_distinct").is_some()
        || children(child(select, "select_expression")?).any(|term| {
            term.kind() == "term"
                && !term
                    .child_by_field_name("value")
                    .is_some_and(|value| matches!(value.kind(), "field" | "all_fields"))
        })
    {
        return None;
    }
    let from = child(node, "from")?;
    if children(from).any(|part| {
        matches!(
            part.kind(),
            "join" | "cross_join" | "apply_join" | "pivot_clause" | "unpivot_clause"
        )
    }) {
        return None;
    }
    let mut relations = children(from).filter(|part| part.kind() == "relation");
    let relation = relations.next()?;
    if relations.next().is_some() {
        return None;
    }
    relation_table(relation, source, ctes)
}

fn update_target(node: Node<'_>, name: String, source: &str, ctes: &Ctes) -> Option<Target> {
    if let Some(from) = child(node, "from") {
        let mut relations = Vec::new();
        sources(from, &mut relations);
        let mut aliases = relations.iter().filter(|relation| {
            relation
                .child_by_field_name("alias")
                .is_some_and(|alias| identifier(alias, source).eq_ignore_ascii_case(&name))
        });
        if let Some(relation) = aliases.next() {
            if aliases.next().is_some() {
                return None;
            }
            return relation_table(*relation, source, ctes);
        }
        let mut matching = relations.iter().filter_map(|relation| {
            let table = object_name(child(*relation, "object_reference")?, source)?;
            let same = table.eq_ignore_ascii_case(&name)
                || (super::short_name(&name) == name
                    && relation.child_by_field_name("alias").is_none()
                    && super::short_name(&table).eq_ignore_ascii_case(&name));
            same.then_some((*relation, table))
        });
        if let Some((relation, table)) = matching.next() {
            if matching.next().is_some() {
                return None;
            }
            return physical(table, ctes, Some(relation.id()));
        }
    }
    physical(name, ctes, None)
}

fn record(procedure: &mut Procedure, node: Node<'_>, table: String, operation: Operation) {
    procedure.accesses.push(Access {
        table,
        line: node.start_position().row + 1,
        operation,
    });
}

fn gap(procedure: &mut Procedure, node: Node<'_>) {
    procedure.gaps.push(Gap {
        line: node.start_position().row + 1,
        reason: "Cannot resolve the write target to a single table".into(),
    });
}

fn write(
    node: Node<'_>,
    source: &str,
    ctes: &Ctes,
    procedure: &mut Procedure,
    operations: &[Operation],
) -> Option<usize> {
    let Some(reference) = child(node, "object_reference") else {
        gap(procedure, node);
        return None;
    };
    let Some(name) = object_name(reference, source) else {
        // A temporary table has no source definition, quoted or not.
        if !reference
            .child_by_field_name("name")
            .is_some_and(|leaf| identifier(leaf, source).starts_with(['@', '#']))
        {
            gap(procedure, reference);
        }
        return None;
    };
    let target = match node.kind() {
        "update" | "delete" => update_target(node, name, source, ctes),
        "query_specification" | "output_clause" => Some(Target {
            table: name,
            relation: None,
        }),
        _ => physical(name, ctes, None),
    };
    let Some(target) = target else {
        gap(procedure, reference);
        return None;
    };
    for operation in operations {
        record(procedure, node, target.table.clone(), *operation);
    }
    target.relation
}

fn read(node: Node<'_>, source: &str, ctes: &Ctes, procedure: &mut Procedure) {
    if let Some(name) = object_name(node, source)
        && !ctes.contains_key(&name.to_lowercase())
    {
        record(procedure, node, name, Operation::Select);
    }
}

fn merge_actions(node: Node<'_>) -> Vec<Operation> {
    let mut operations = Vec::new();
    for clause in children(node).filter(|part| part.kind() == "merge_when_clause") {
        let operation = children(clause).find_map(|part| match part.kind() {
            "keyword_insert" => Some(Operation::Insert),
            "keyword_update" => Some(Operation::Update),
            "keyword_delete" => Some(Operation::Delete),
            _ => None,
        });
        if let Some(operation) = operation
            && !operations.contains(&operation)
        {
            operations.push(operation);
        }
    }
    operations
}

fn walk(
    node: Node<'_>,
    source: &str,
    ctes: &Ctes,
    procedure: &mut Procedure,
    mut suppressed: Option<usize>,
) {
    match node.kind() {
        // Independent nested statements belong to the driver. CTE statements
        // are entered explicitly below.
        "statement" => return,
        "insert" => {
            write(node, source, ctes, procedure, &[Operation::Insert]);
        }
        "output_clause" | "query_specification" if child(node, "keyword_into").is_some() => {
            write(node, source, ctes, procedure, &[Operation::Insert]);
        }
        "update" => suppressed = write(node, source, ctes, procedure, &[Operation::Update]),
        "delete" => suppressed = write(node, source, ctes, procedure, &[Operation::Delete]),
        "merge" => {
            write(node, source, ctes, procedure, &merge_actions(node));
            // Bare USING tables are direct object references. Joined sources
            // are represented by the relation nodes walked below.
            let using = children(node)
                .skip_while(|part| part.kind() != "keyword_using")
                .take_while(|part| part.kind() != "keyword_on")
                .find(|part| part.kind() == "object_reference");
            if let Some(using) = using {
                read(using, source, ctes, procedure);
            }
        }
        "relation" | "changetable" if suppressed != Some(node.id()) => {
            if let Some(reference) = child(node, "object_reference") {
                read(reference, source, ctes, procedure);
            }
        }
        _ => {}
    }
    for part in children(node) {
        walk(part, source, ctes, procedure, suppressed);
    }
}

fn statement_in_scope(
    node: Node<'_>,
    source: &str,
    inherited: &Ctes,
    procedure: &mut Procedure,
    suppressed: Option<usize>,
) {
    let mut ctes = inherited.clone();
    let mut definitions = Vec::new();
    for definition in children(node).filter(|part| part.kind() == "cte") {
        let Some(name) = definition.child_by_field_name("name") else {
            continue;
        };
        let Some(query) = child(definition, "statement") else {
            continue;
        };
        let key = identifier(name, source).to_lowercase();
        // A recursive reference is already in scope in its own definition.
        ctes.insert(key.clone(), None);
        let writable = writable_query(query, source, &ctes);
        definitions.push((query, ctes.clone()));
        ctes.insert(key, writable);
    }
    // Find the exact base relation for a write through a CTE before recording
    // reads in the CTE body. Independent occurrences of that table still read.
    let suppressed = suppressed.or_else(|| {
        let write = children(node).find(|part| matches!(part.kind(), "update" | "delete"))?;
        let name = object_name(child(write, "object_reference")?, source)?;
        update_target(write, name, source, &ctes)?.relation
    });
    for (query, scope) in definitions {
        statement_in_scope(query, source, &scope, procedure, suppressed);
    }
    for part in children(node).filter(|part| part.kind() != "cte") {
        walk(part, source, &ctes, procedure, suppressed);
    }
}

pub(super) fn statement(node: Node<'_>, source: &str, procedure: &mut Procedure) {
    let ctes = Ctes::new();
    if node.kind() == "statement" {
        statement_in_scope(node, source, &ctes, procedure, None);
    } else {
        walk(node, source, &ctes, procedure, None);
    }
}
