//! Narrow a class plan only when declarations have a stable, file-local
//! method order. A method slot is local to one content hash, never a DB ID.
use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::Result;
use rusqlite::Connection;

use super::{Changed, Member, Projects, Summary, classes::Plan, types};
use crate::{
    csharp::{
        Class, Method, Types,
        lookup::{candidates, namespace_of},
    },
    graph::{receiver_names, receiver_type},
};

// An entry per method in declaration order, including methods with no calls.
// None keeps the class plan for bindings that depend on more than a method.
type Calls = BTreeMap<String, Vec<Vec<(String, String)>>>;
type Mask = HashMap<String, Vec<bool>>;
type Names = HashMap<String, HashMap<String, Vec<String>>>;

fn simple(owner: &str, class: &Class) -> bool {
    // A qualified type can contain a comment between tokens. Avoid persisting
    // the text or producing a different lookup key by stripping the comment.
    // A `~` marks one of several parts of a class in one file.
    let unsafe_key = |s: &str| s.contains(['/', '"', '\'', '#', '~']);
    if unsafe_key(owner)
        // Its identity names the file, which these summaries do not.
        || class.file_local
        || class.contract
        || class.channel.is_some()
        || !class.bases.is_empty()
        || !class.controls.is_empty()
        || !class.commands.is_empty()
    {
        return false;
    }
    let mut seen = HashSet::new();
    class.methods.iter().all(|m| {
        !m.constructor
            && !m.operation
            && m.effects.is_empty()
            && !m.calls.iter().any(|c| {
                c.name == "ShowDialog"
                    || unsafe_key(&c.name)
                    || receiver_type(owner, class, c).is_some_and(unsafe_key)
            })
            && seen.insert((&m.name, &m.params, m.site.line))
    })
}

pub(super) fn encode(types: &Types) -> serde_json::Result<Vec<u8>> {
    let mut result = Calls::new();
    for (owner, class) in types {
        if !simple(owner, class) {
            return serde_json::to_vec(&None::<Calls>);
        }
        let mut methods = Vec::with_capacity(class.methods.len());
        for method in &class.methods {
            let mut calls = Vec::new();
            for call in &method.calls {
                for ty in receiver_names(owner, class, call) {
                    calls.push((ty.to_owned(), call.name.clone()));
                }
            }
            calls.sort_unstable();
            calls.dedup();
            methods.push(calls);
        }
        result.insert(owner.clone(), methods);
    }
    serde_json::to_vec(&result)
}

fn declarations_match(left: &Method, right: &Method) -> bool {
    left.site == right.site
        && left.name == right.name
        && left.params == right.params
        && left.param_names == right.param_names
        && left.inheritable == right.inheritable
        && left.is_static == right.is_static
        && left.access == right.access
        && left.explicit == right.explicit
        && left.overrides == right.overrides
        && left.optional == right.optional
        && left.variadic == right.variadic
        && left.type_params == right.type_params
}

// What lookup reads besides method names.
fn same_members(left: &Class, right: &Class) -> bool {
    left.fields == right.fields
        && left.properties == right.properties
        && left.statics == right.statics
        && left.private == right.private
        && left.events == right.events
        && left.hidden == right.hidden
        && left.nested == right.nested
        && left.interface == right.interface
        && left.usings == right.usings
        && left.type_params == right.type_params
        && left.delegate == right.delegate
}

fn groups(class: &Class) -> BTreeMap<&str, Vec<(usize, &Method)>> {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for (i, method) in class.methods.iter().enumerate() {
        groups
            .entry(method.name.as_str())
            .or_default()
            .push((i, method));
    }
    groups
}

fn compare(before: &Types, after: &Types, owners: &[String], names: &mut Names) -> Option<Mask> {
    if !before.keys().eq(after.keys()) {
        return None;
    }
    let mut mask = Mask::new();
    for (owner, class) in after {
        let prior = &before[owner];
        if !simple(owner, prior) || !simple(owner, class) || !same_members(class, prior) {
            return None;
        }
        let mut selected = vec![false; class.methods.len()];
        let mut old = groups(prior);
        let mut changed = Vec::new();
        for (name, methods) in groups(class) {
            let earlier = old.remove(name).unwrap_or_default();
            // An overload change can alter both dispatch and the displayed
            // identity of every surviving declaration with the same name.
            let same = earlier.len() == methods.len()
                && earlier
                    .iter()
                    .zip(&methods)
                    .all(|((_, a), (_, b))| declarations_match(a, b));
            if same {
                for ((_, a), (i, b)) in earlier.into_iter().zip(methods) {
                    selected[i] = a != b;
                }
            } else {
                changed.push(name);
                for (i, _) in methods {
                    selected[i] = true;
                }
            }
        }
        for name in changed.into_iter().chain(old.into_keys()) {
            names
                .entry(owner.clone())
                .or_default()
                .entry(name.into())
                .or_default()
                .extend_from_slice(owners);
        }
        mask.insert(owner.clone(), selected);
    }
    Some(mask)
}

pub(super) fn narrow(
    db: &Connection,
    files: &[Member<'_>],
    previous: &BTreeMap<String, Vec<u8>>,
    projects: &Projects,
    summaries: &HashMap<Vec<u8>, Summary>,
    plan: &mut Plan,
    changed: &mut Changed,
) -> Result<()> {
    // Callers through another class's member are not listed by method.
    if plan.exposed {
        return Ok(());
    }
    let mut read = db.prepare("SELECT facts FROM contents WHERE hash=?")?;
    let mut names = Names::new();
    // Types of removed files. Any call that could name one is compared again.
    let mut removed_types: HashMap<String, Vec<String>> = HashMap::new();
    let mut edits = HashMap::new();
    for (i, file) in files.iter().enumerate() {
        let Some(old) = previous.get(file.path) else {
            continue;
        };
        if !plan.independent(i) {
            return Ok(());
        }
        let before = types(&mut read, old)?;
        if let Some(earlier) = &file.earlier {
            // Project edits never take this path. A removed file has only
            // its old owners, and every method it supplied has disappeared.
            for (owner, class) in &before {
                if !simple(owner, class) {
                    return Ok(());
                }
                removed_types
                    .entry(owner.clone())
                    .or_default()
                    .extend_from_slice(earlier);
                let removed = names.entry(owner.clone()).or_default();
                for name in groups(class).into_keys() {
                    removed
                        .entry(name.to_owned())
                        .or_default()
                        .extend_from_slice(earlier);
                }
            }
            edits.insert(i, Mask::new());
            continue;
        }
        let after = types(&mut read, file.hash)?;
        let Some(mask) = compare(&before, &after, &file.owners, &mut names) else {
            return Ok(());
        };
        edits.insert(i, mask);
    }

    // Until all edited files pass the checks above the class plan is intact.
    for (i, file) in files.iter().enumerate() {
        if !plan.dirty[i] {
            continue;
        }
        let edited = edits.remove(&i);
        let keep_file = edited.is_some();
        let mut mask = edited.unwrap_or_default();
        if !names.is_empty() && !file.owners.is_empty() {
            if !plan.independent(i) {
                continue;
            }
            let calls: Option<Calls> = serde_json::from_slice(&summaries[file.hash].method_calls)?;
            let Some(calls) = calls else { continue };
            // Every name that a call judged again can mean.
            let mut looked = HashSet::new();
            for (owner, methods) in calls {
                let summary = &summaries[file.hash];
                let usings = (summary.links.iter().position(|links| links.name == owner))
                    .map_or(&[][..], |at| summary.scopes.get(at));
                let selected = mask
                    .entry(owner.clone())
                    .or_insert_with(|| vec![false; methods.len()]);
                for (slot, uses) in selected.iter_mut().zip(methods) {
                    let mut again = false;
                    for (written, name) in &uses {
                        for ty in candidates(namespace_of(&owner), usings, written) {
                            let renamed = names.get(&ty).and_then(|m| m.get(name));
                            let targets: Vec<_> = (renamed.into_iter())
                                .chain(removed_types.get(&ty))
                                .flatten()
                                .collect();
                            for project in &file.owners {
                                if targets.iter().any(|t| projects.references(project, t)) {
                                    *slot = true;
                                    again = true;
                                    if !keep_file {
                                        changed
                                            .rebind
                                            .entry((project.clone(), owner.clone()))
                                            .or_default()
                                            .insert((ty.clone(), name.clone()));
                                    }
                                }
                            }
                        }
                    }
                    if again && !keep_file {
                        for (written, _) in &uses {
                            looked.extend(candidates(namespace_of(&owner), usings, written));
                        }
                    }
                }
                if !keep_file && selected.iter().any(|&v| v) {
                    // A shared file can see a different set of declarations
                    // from each project. An empty set preserves all its calls.
                    for p in &file.owners {
                        changed
                            .rebind
                            .entry((p.clone(), owner.clone()))
                            .or_default();
                    }
                }
            }
            if !keep_file {
                // The graph looks up each such call in full, so all that it
                // can reach is read, not only the types that changed.
                plan.limit_receivers(i, files, summaries, |ty| looked.contains(ty));
            }
        }
        // Deleted declarations still require node reconciliation, even if
        // none of the surviving methods in that file has a changed body.
        plan.dirty[i] = keep_file || mask.values().flatten().any(|v| *v);
        if plan.dirty[i] {
            for (owner, selected) in mask {
                if !selected.iter().all(|v| *v) {
                    for project in &file.owners {
                        changed
                            .methods
                            .insert((project.clone(), owner.clone()), selected.clone());
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::csharp;

    fn parse(source: &str) -> Types {
        let mut types = Types::new();
        csharp::extract("", source, &mut types).unwrap();
        types
    }

    #[test]
    fn type_comments_are_not_saved_as_call_names() {
        let types = parse("class Caller { Demo./*marker*/Hub h; void Run() { h.Go(); } }");
        let data = String::from_utf8(encode(&types).unwrap()).unwrap();
        assert!(!data.contains("marker"));
    }

    #[test]
    fn compare_distinguishes_one_changed_body_from_a_changed_overload_group() {
        let text = "class Hub { void A() { B(); } void A(int n) {} void B() {} }";
        let old = parse(text);
        let mut names = Names::new();
        let body = parse(&text.replace("B();", "A(1);"));
        let mask = compare(&old, &body, &["App".into()], &mut names).unwrap();
        assert_eq!(mask["Hub"], [true, false, false]);
        assert!(names.is_empty());
        let renamed = parse(&text.replace("A(int n)", "C(int n)"));
        let mask = compare(&old, &renamed, &["App".into()], &mut names).unwrap();
        assert_eq!(mask["Hub"], [true, true, false]);
        assert_eq!(names["Hub"]["A"], ["App"]);
        assert_eq!(names["Hub"]["C"], ["App"]);
    }
}
