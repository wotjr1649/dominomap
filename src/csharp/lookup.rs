//! C# name lookup for the type names that one file writes.
//!
//! A looked-up name is written as its full name, so that partial declarations
//! from files with other `using` directives can be merged afterwards. Several
//! matches are separated by `|`, a type outside any namespace is written with
//! `global::`, and a name that a member hides starts with `?`. A generic type
//! ends with a backtick and its number of type parameters, as in metadata.
use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use super::Types;
use crate::project::Projects;

// A `using` directive or alias, with the number of namespace parts around it.
// Every class of a file stores its directives, so the stored names are short.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Using {
    #[serde(rename = "d", default, skip_serializing_if = "is_zero")]
    pub depth: usize,
    #[serde(rename = "a", default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(rename = "t")]
    pub target: String,
}

fn is_zero(depth: &usize) -> bool {
    *depth == 0
}

// The directive lists of one file, each stored once, and which of them each of
// its classes sees. The classes are counted in the order of `Types`.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Scopes {
    #[serde(rename = "l")]
    lists: Vec<Vec<Using>>,
    // Empty where all classes see the first list.
    #[serde(rename = "c", default, skip_serializing_if = "Vec::is_empty")]
    classes: Vec<usize>,
}

impl Scopes {
    pub fn new<'a>(usings: impl Iterator<Item = &'a Vec<Using>>) -> Self {
        let mut lists: Vec<Vec<Using>> = Vec::new();
        let mut classes: Vec<_> = usings
            .map(|list| {
                lists
                    .iter()
                    .position(|known| known == list)
                    .unwrap_or_else(|| {
                        lists.push(list.clone());
                        lists.len() - 1
                    })
            })
            .collect();
        if lists.len() < 2 {
            classes.clear();
        }
        Self { lists, classes }
    }

    pub fn get(&self, class: usize) -> &[Using] {
        let list = self.classes.get(class).copied().unwrap_or(0);
        self.lists.get(list).map_or(&[], Vec::as_slice)
    }
}

// `A.B<int, T>.C` names `A.B\`2.C`. Arrays, tuples and expressions name no type
// here.
pub(crate) fn dotted(written: &str) -> Option<String> {
    let mut name = String::new();
    let mut depth = 0usize;
    // Open tuples and array ranks, whose commas separate no type arguments.
    let mut grouped = 0usize;
    let mut arguments = 0usize;
    let mut chars = written.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '/' if depth > 0 && chars.peek() == Some(&'/') => {
                chars.find(|&c| c == '\n');
            }
            '/' if depth > 0 && chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                chars.find(|&c| std::mem::replace(&mut last, c) == '*' && c == '/');
            }
            '(' | '[' if depth > 0 => grouped += 1,
            ')' | ']' if depth > 0 => grouped = grouped.saturating_sub(1),
            '<' => {
                if depth == 0 {
                    arguments = 1;
                }
                depth += 1;
            }
            '>' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    name.push_str(&format!("`{arguments}"));
                }
            }
            ',' if depth == 1 && grouped == 0 => arguments += 1,
            _ if depth > 0 => {}
            c if c.is_alphanumeric() || matches!(c, '_' | '.' | ':' | '`') => name.push(c),
            _ => return None,
        }
    }
    let starts = |part: &str| part.starts_with(|c: char| c.is_alphabetic() || c == '_');
    (depth == 0 && name.split("::").all(|side| side.split('.').all(starts))).then_some(name)
}

pub(crate) fn namespace_of(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(namespace, _)| namespace)
}

fn join(left: &str, right: &str) -> String {
    match (left.is_empty(), right.is_empty()) {
        (true, _) => right.to_owned(),
        (_, true) => left.to_owned(),
        _ => format!("{left}.{right}"),
    }
}

// The namespace and each one around it, ending with the global one.
fn levels(namespace: &str) -> Vec<&str> {
    let mut found = vec![""];
    found.extend(namespace.match_indices('.').map(|(at, _)| &namespace[..at]));
    if !namespace.is_empty() {
        found.push(namespace);
    }
    found
}

// Every full name that a lookup of `written` could consult. Any of them can
// change what the name means, so a refresh follows them all.
pub(crate) fn candidates(namespace: &str, usings: &[Using], written: &str) -> Vec<String> {
    let Some(name) = dotted(written) else {
        return Vec::new();
    };
    if let Some(full) = name.strip_prefix("global::") {
        return vec![full.to_owned()];
    }
    let levels = levels(namespace);
    let (first, rest) = name
        .split_once("::")
        .or_else(|| name.split_once('.'))
        .unwrap_or((&name, ""));
    let mut found: Vec<_> = levels.iter().map(|level| join(level, &name)).collect();
    for using in usings {
        let tail = match &using.alias {
            Some(alias) if alias == first => rest,
            None if rest.is_empty() => first,
            _ => continue,
        };
        match using.target.strip_prefix("global::") {
            Some(target) => found.push(join(target, tail)),
            None => found.extend(
                levels
                    .iter()
                    .take(using.depth + 1)
                    .map(|level| join(&join(level, &using.target), tail)),
            ),
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

// The types and namespaces that the scanned sources declare, by project.
#[derive(Default)]
pub(crate) struct Declarations {
    // A type is public in a project when any part of it there says so.
    types: HashMap<String, BTreeMap<String, bool>>,
    namespaces: HashMap<String, BTreeSet<String>>,
    // The `file` types, by project. Only their own file looks them up.
    file_types: BTreeSet<(String, String)>,
}

impl Declarations {
    // Each type as its name, whether it is public and whether it is a `file` type.
    pub fn add<'a>(
        &mut self,
        project: &str,
        names: impl IntoIterator<Item = (&'a str, bool, bool)>,
    ) {
        for (name, public, file_local) in names {
            let name = super::plain(name);
            if file_local {
                self.file_types
                    .insert((project.to_owned(), name.to_owned()));
            } else {
                match self.types.get_mut(name) {
                    Some(projects) => match projects.get_mut(project) {
                        Some(known) => *known |= public,
                        None => {
                            projects.insert(project.to_owned(), public);
                        }
                    },
                    None => {
                        let projects = BTreeMap::from([(project.to_owned(), public)]);
                        self.types.insert(name.to_owned(), projects);
                    }
                }
            }
            let mut namespace = namespace_of(name);
            while !namespace.is_empty() {
                match self.namespaces.get_mut(namespace) {
                    Some(projects) if projects.contains(project) => {}
                    Some(projects) => {
                        projects.insert(project.to_owned());
                    }
                    None => {
                        let projects = BTreeSet::from([project.to_owned()]);
                        self.namespaces.insert(namespace.to_owned(), projects);
                    }
                }
                namespace = namespace_of(namespace);
            }
        }
    }

    // Whether a type that both declare is public in one and not in the other, or
    // the `file` types differ. Such an edit changes what names elsewhere mean.
    pub fn access_changed(&self, other: &Self) -> bool {
        let public = self.types.iter().any(|(name, projects)| {
            projects.iter().any(|(project, public)| {
                let now = other.types.get(name).and_then(|p| p.get(project));
                now.is_some_and(|now| now != public)
            })
        });
        public || self.file_types != other.file_types
    }

    // The namespaces that each of these projects can name.
    pub fn visible_namespaces<'a>(
        &'a self,
        projects: &Projects,
        viewers: &BTreeSet<String>,
    ) -> BTreeSet<(String, &'a str)> {
        let mut found = BTreeSet::new();
        for (namespace, declaring) in &self.namespaces {
            for viewer in viewers {
                if declaring.iter().any(|to| projects.references(viewer, to)) {
                    found.insert((viewer.clone(), namespace.as_str()));
                }
            }
        }
        found
    }

    // Write each looked-up name of one file's declarations in full.
    pub fn resolve(&self, projects: &Projects, project: &str, types: &mut Types) {
        let file_types: BTreeMap<_, _> = (types.keys().zip(types.values()))
            .filter(|(_, class)| class.file_local)
            .map(|(name, _)| {
                (
                    super::plain(name).to_owned(),
                    super::whole(name).into_owned(),
                )
            })
            .collect();
        for (owner, class) in types {
            let view = View {
                declared: self,
                projects,
                project,
                namespace: namespace_of(owner),
                usings: &class.usings,
                hidden: &class.hidden,
                nested: &class.nested,
                generics: &[],
                file_types: &file_types,
                any_access: false,
            };
            let members: BTreeMap<_, _> = class
                .fields
                .iter()
                .chain(&class.properties)
                .filter_map(|(member, written)| Some((member.clone(), view.resolve(written)?)))
                .collect();
            for base in &mut class.bases {
                if let Some(full) = view.resolve(base) {
                    *base = full;
                }
            }
            if let Some(full) = class.channel.as_deref().and_then(|c| view.resolve(c)) {
                class.channel = Some(full);
            }
            for call in class.methods.iter_mut().flat_map(|m| &mut m.calls) {
                let generics = call.generics.clone();
                let view = View {
                    generics: &generics,
                    ..view
                };
                call.target = call.local_type.as_deref().and_then(|ty| view.resolve(ty));
                if call.construction && call.target.is_none() {
                    let any = View {
                        any_access: true,
                        ..view
                    };
                    call.hidden_target = call.local_type.as_deref().and_then(|ty| any.resolve(ty));
                }
                // An alias can construct a class of another name.
                if call.construction
                    && let Some(full) = call.target.as_deref()
                    && !full.contains(['|', '?'])
                {
                    let short = super::base_name(full);
                    if call.name != short {
                        call.name = short.to_owned();
                    }
                }
                if let Some((first, member)) = call.static_receiver() {
                    call.static_type = view
                        .resolve(first)
                        .map(|full| (full, String::new()))
                        .or_else(|| Some((view.resolve(member?.0)?, member?.1.to_owned())));
                }
            }
            class.members = members;
        }
    }
}

// What the directives and namespace around one declaration can see.
#[derive(Clone, Copy)]
struct View<'a> {
    declared: &'a Declarations,
    projects: &'a Projects,
    project: &'a str,
    namespace: &'a str,
    usings: &'a [Using],
    // Type parameters of the class, its nested types, and the type parameters
    // in scope at a call.
    hidden: &'a BTreeSet<String>,
    nested: &'a BTreeSet<String>,
    generics: &'a [String],
    // The `file` types of the file that writes the name, with their identity.
    file_types: &'a BTreeMap<String, String>,
    // Take the internal types of referenced projects as visible.
    any_access: bool,
}

impl View<'_> {
    fn has_type(&self, name: &str) -> bool {
        self.file_types.contains_key(name)
            || self.declared.types.get(name).is_some_and(|to| {
                let shows = |(to, &public): (&String, &bool)| {
                    self.projects
                        .shows(self.project, to, public || self.any_access)
                };
                to.iter().any(shows)
            })
    }

    fn has_namespace(&self, name: &str) -> bool {
        self.declared.namespaces.get(name).is_some_and(|to| {
            to.iter()
                .any(|to| self.projects.references(self.project, to))
        })
    }

    // `Type.Member` names a member, not a type.
    fn is_member(&self, full: &str) -> bool {
        !self.has_type(full) && self.has_type(namespace_of(full))
    }

    // A directive reads its target from its own namespace outwards. A target
    // outside the sources stays as written.
    fn target(&self, using: &Using) -> String {
        if let Some(target) = using.target.strip_prefix("global::") {
            return target.to_owned();
        }
        levels(self.namespace)
            .into_iter()
            .take(using.depth + 1)
            .rev()
            .map(|level| join(level, &using.target))
            .find(|name| self.has_namespace(name) || self.has_type(name))
            .unwrap_or_else(|| using.target.clone())
    }

    // The order of C#: from the inner namespace outwards, declarations first,
    // then the aliases and `using` directives written at that level. None means
    // that the written name stands for itself.
    fn resolve(&self, written: &str) -> Option<String> {
        let mark = |full: String| {
            // A `file` type of this file has an identity of its own.
            let full = self.file_types.get(&full).cloned().unwrap_or(full);
            if full.contains('.') {
                full
            } else {
                format!("global::{full}")
            }
        };
        let name = dotted(written)?;
        if let Some(full) = name.strip_prefix("global::") {
            return self.has_type(full).then(|| mark(full.to_owned()));
        }
        if let Some((alias, rest)) = name.split_once("::") {
            let using = self
                .usings
                .iter()
                .rev()
                .find(|u| u.alias.as_deref() == Some(alias))?;
            let full = join(&self.target(using), rest);
            return (!self.is_member(&full)).then(|| mark(full));
        }
        let (first, rest) = name.split_once('.').unwrap_or((&name, ""));
        if self.hidden.contains(first)
            || self.nested.contains(first)
            || self.generics.iter().any(|name| name == first)
        {
            return Some(format!("?{name}"));
        }
        for (depth, level) in levels(self.namespace).into_iter().enumerate().rev() {
            let here = join(level, first);
            if rest.is_empty() {
                if self.has_type(&here) {
                    return Some(mark(here));
                }
                if self.has_namespace(&here) {
                    return None;
                }
            } else if self.has_namespace(&here) {
                let full = join(level, &name);
                return self.has_type(&full).then(|| mark(full));
            } else if self.has_type(&here) {
                // A nested type, which is not analyzed.
                return None;
            }
            let written_here = || self.usings.iter().filter(move |u| u.depth == depth);
            if let Some(using) = written_here().find(|u| u.alias.as_deref() == Some(first)) {
                let full = join(&self.target(using), rest);
                return (rest.is_empty() || !self.is_member(&full)).then(|| mark(full));
            }
            if rest.is_empty() {
                let found: BTreeSet<_> = written_here()
                    .filter(|u| u.alias.is_none())
                    .map(|u| join(&self.target(u), first))
                    .filter(|full| self.has_type(full))
                    .map(mark)
                    .collect();
                if !found.is_empty() {
                    return Some(found.into_iter().collect::<Vec<_>>().join("|"));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refresh_follows_every_name_that_lookup_can_reach() {
        let usings = [
            Using {
                depth: 0,
                alias: None,
                target: "Data".into(),
            },
            Using {
                depth: 2,
                alias: Some("Db".into()),
                target: "Store.Orders".into(),
            },
        ];
        assert_eq!(
            candidates("Shop.Ui", &usings, "Rows<int>"),
            ["Data.Rows`1", "Rows`1", "Shop.Rows`1", "Shop.Ui.Rows`1"]
        );
        assert_eq!(
            candidates("Shop.Ui", &usings, "Db"),
            [
                "Data.Db",
                "Db",
                "Shop.Db",
                "Shop.Store.Orders",
                "Shop.Ui.Db",
                "Shop.Ui.Store.Orders",
                "Store.Orders",
            ]
        );
        assert_eq!(candidates("Shop", &usings, "global::Rows"), ["Rows"]);
        assert!(candidates("Shop", &usings, "Rows[]").is_empty());
        assert_eq!(dotted("A.B<C.D<E, F>>.G").as_deref(), Some("A.B`1.G"));
        assert_eq!(dotted("Map<int, List<int>>").as_deref(), Some("Map`2"));
        let grouped = "Box<(int A, (int, int)[,] B) /* , > */>";
        assert_eq!(dotted(grouped).as_deref(), Some("Box`1"));
        assert_eq!(dotted("Box<int // , >\n[,,]>").as_deref(), Some("Box`1"));
        assert_eq!(dotted("Box<int>[]"), None);
        assert_eq!(dotted("a.B()"), None);
    }
}
