//! Resolve the scope of a C# refresh before loading full class bodies.
//! A vertex is a file. Partial declarations join their files, so a write
//! cannot remove a sibling class or a different project view of a shared file.
use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{Member, Summary};
use crate::{
    csharp::{
        self, base_name,
        lookup::{Scopes, Using, candidates, namespace_of},
    },
    project::Projects,
};

// Names as the file wrote them. The plan looks up each one, since any name that
// lookup can reach may change what a call means. The directives that a class
// sees are in the file's `Scopes`.
#[derive(Serialize, Deserialize)]
pub(super) struct Links {
    pub(super) name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) public: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) file_local: bool,
    // What kind of type it is decides whether a member of it hides a method.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    delegate: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    receivers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    bases: Vec<String>,
    // Types of members that other classes can reach: through the class name,
    // and from a derived class.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    statics: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    inherited: Vec<String>,
}

fn distinct<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut found: Vec<_> = names
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

pub(super) fn summarize(types: &csharp::Types) -> (Scopes, Vec<Links>) {
    let scopes = Scopes::new(types.values().map(|class| &class.usings));
    let links = types
        .iter()
        .map(|(owner, class)| {
            // Keep potential receivers even when no method matched. A partial
            // declaration may hold a field used by a call in a different file.
            let calls = || class.methods.iter().flat_map(|m| &m.calls);
            let static_types = calls()
                .filter_map(|call| call.static_receiver())
                .flat_map(|(all, member)| [Some(all), member.map(|(ty, _)| ty)])
                .flatten();
            let receivers = distinct(
                (class.fields.values())
                    .chain(class.properties.values())
                    .chain(&class.channel)
                    .chain(calls().filter_map(|call| call.local_type.as_ref()))
                    .map(String::as_str)
                    .chain(static_types),
            );
            let reachable = |shared: bool| {
                distinct(
                    (class.fields.iter().chain(&class.properties))
                        .filter(|(name, _)| !class.private.contains(*name))
                        .filter(|(name, _)| !shared || class.statics.contains(*name))
                        .map(|(_, ty)| ty.as_str()),
                )
            };
            let bases: Vec<_> = (class.bases.iter())
                .map(|base| csharp::base_type(base))
                .collect();
            Links {
                name: csharp::plain(owner).to_owned(),
                public: class.public,
                file_local: class.file_local,
                delegate: class.delegate,
                receivers,
                bases: distinct(bases.iter().map(String::as_str)),
                statics: reachable(true),
                inherited: reachable(false),
            }
        })
        .collect();
    (scopes, links)
}

#[derive(Default)]
struct Relations {
    parts: Vec<usize>,
    receivers: Vec<usize>,
    users: Vec<usize>,
    bases: Vec<usize>,
    derived: Vec<usize>,
    // Files whose member types this file gives to others, and the reverse.
    exposes: Vec<usize>,
    exposers: Vec<usize>,
}

pub(super) struct Plan {
    pub dirty: Vec<bool>,
    links: Vec<Relations>,
    // A changed type reaches callers through another class's member.
    pub exposed: bool,
}

fn expand(
    set: &mut [bool],
    links: &[Relations],
    next: impl Fn(&Relations) -> (&[usize], &[usize]),
) {
    let mut pending: Vec<_> = (0..set.len()).filter(|&id| set[id]).collect();
    while let Some(id) = pending.pop() {
        let file = &links[id];
        let (first, second) = next(file);
        for &neighbor in file.parts.iter().chain(first).chain(second) {
            if !set[neighbor] {
                set[neighbor] = true;
                pending.push(neighbor);
            }
        }
    }
}

pub(super) fn plan(
    files: &[Member<'_>],
    summaries: &HashMap<Vec<u8>, Summary>,
    previous: &BTreeMap<String, Vec<u8>>,
    old: &Projects,
    current: &Projects,
) -> Plan {
    let mut links: Vec<_> = (0..files.len()).map(|_| Relations::default()).collect();
    let mut changed = vec![false; files.len()];
    let mut dirty = changed.clone();
    let mut declarations: HashMap<&str, HashMap<&str, usize>> = HashMap::new();
    let mut sources = Vec::new();
    // Files whose types can have become another kind, or stopped being seen.
    let mut reshaped = vec![false; files.len()];
    for (id, file) in files.iter().enumerate() {
        let earlier = file.earlier.as_ref().unwrap_or(&file.owners);
        let prior_hash = previous.get(file.path);
        changed[id] = prior_hash.is_some() || earlier != &file.owners;
        let snapshots = [
            (&file.owners, file.hash),
            (earlier, prior_hash.unwrap_or(file.hash)),
        ];
        let kinds = |hash: &Vec<u8>| {
            let links = summaries[hash].links.iter();
            links.map(|class| (&class.name, class.delegate))
        };
        reshaped[id] = earlier != &file.owners
            || prior_hash.is_some_and(|prior| !kinds(prior).eq(kinds(file.hash)));
        for (owners, hash) in snapshots.into_iter().take(1 + usize::from(changed[id])) {
            let summary = &summaries[hash];
            for project in owners {
                for (at, class) in summary.links.iter().enumerate() {
                    let owners = declarations.entry(&class.name).or_default();
                    let other = *owners.entry(project).or_insert(id);
                    if other != id {
                        links[id].parts.push(other);
                        links[other].parts.push(id);
                    }
                    sources.push((id, project, class, summary.scopes.get(at)));
                }
            }
        }
    }
    let short: HashSet<&str> = declarations.keys().map(|name| base_name(name)).collect();
    // The files and projects that declare any name a written type can reach.
    let reached = |class: &Links, usings: &[Using], names: &[String]| {
        let aliased = usings.iter().any(|using| using.alias.is_some());
        let mut found = Vec::new();
        for written in names {
            if !aliased && !short.contains(base_name(written)) {
                continue;
            }
            for name in candidates(namespace_of(&class.name), usings, written) {
                if let Some(declared) = declarations.get(name.as_str()) {
                    found.extend(declared.iter().map(|(&project, &file)| (project, file)));
                }
            }
        }
        found
    };
    // Whether a project saw the target before and sees it now.
    let sees = |project: &str, target: &str| {
        let was = old.references(project, target);
        (was, current.references(project, target))
    };
    let mut inherited = Vec::new();
    // References are directional. A missing external type is not a shared
    // declaration and must not connect all of its users to each other.
    for &(id, project, class, usings) in &sources {
        for (names, base) in [(&class.receivers, false), (&class.bases, true)] {
            for (target, to) in reached(class, usings, names) {
                let (was, visible) = sees(project, target);
                if !was && !visible {
                    continue;
                }
                if base {
                    links[id].bases.push(to);
                    links[to].derived.push(id);
                    changed[id] |= was != visible;
                } else {
                    links[id].receivers.push(to);
                    links[to].users.push(id);
                    dirty[id] |= was != visible;
                }
            }
        }
        for (names, from_derived) in [(&class.statics, false), (&class.inherited, true)] {
            for (target, to) in reached(class, usings, names) {
                let (was, visible) = sees(project, target);
                if was || visible {
                    inherited.push((id, to, from_derived));
                    // What this class shows others is another type now.
                    changed[id] |= was != visible;
                }
            }
        }
    }
    for (id, to, from_derived) in inherited {
        // Only a derived class reads a member without naming its class.
        if !from_derived || !links[id].derived.is_empty() {
            links[id].exposes.push(to);
            links[to].exposers.push(id);
        } else if !links[id].bases.is_empty() {
            // Its member hides a base method or not by the kind of its type.
            links[id].exposes.push(to);
            if reshaped[to] {
                links[to].exposers.push(id);
            }
        }
    }

    // A changed base can alter every descendant's inherited method lookup.
    // A server can also change the reverse link from its WCF contract, and a
    // member's type can change what its users call.
    expand(&mut changed, &links, |r| (&r.derived, &r.exposers));
    let exposed = (links.iter().zip(&changed)).any(|(r, &is)| is && !r.exposers.is_empty());
    for (id, related) in links.iter().enumerate() {
        if changed[id] {
            dirty[id] = true;
            for &caller in related.users.iter().chain(&related.bases) {
                dirty[caller] = true;
            }
        }
    }
    expand(&mut dirty, &links, |_| (&[], &[]));
    Plan {
        dirty,
        links,
        exposed,
    }
}

impl Plan {
    pub(super) fn limit_receivers(
        &mut self,
        id: usize,
        files: &[Member<'_>],
        summaries: &HashMap<Vec<u8>, Summary>,
        affected: impl Fn(&str) -> bool,
    ) {
        // Retain competing declarations in other visible projects too.
        self.links[id].receivers.retain(|&target| {
            summaries[files[target].hash]
                .links
                .iter()
                .any(|ty| affected(&ty.name))
        });
    }

    pub(super) fn independent(&self, id: usize) -> bool {
        let r = &self.links[id];
        r.parts.is_empty() && r.derived.is_empty() && r.bases.is_empty()
    }

    pub(super) fn load(&self) -> Vec<bool> {
        let links = &self.links;
        // Direct receivers and possible implementations supply definitions only.
        // Follow their bases and member types, without invalidating co-callers.
        let mut load = self.dirty.clone();
        for (id, related) in links.iter().enumerate() {
            if self.dirty[id] {
                for &target in related.receivers.iter().chain(&related.derived) {
                    load[target] = true;
                }
            }
        }
        expand(&mut load, links, |r| (&r.bases, &r.exposes));
        load
    }
}

#[test]
fn changing_one_consumer_does_not_pull_in_the_other_consumer() {
    let source = [
        "partial class A { Shared s; }",
        "partial class A { void Call() { s.Save(); } } class Sibling {}",
        "class B { Shared s; void Call() { s.Save(); } }",
        "class Shared : Parent { public void Save() {} }",
        "class Parent {}",
    ];
    let paths = ["A.cs", "Part.cs", "B.cs", "Shared.cs", "Parent.cs"];
    let hashes = [vec![0], vec![1], vec![2], vec![3], vec![4]];
    let mut summaries = HashMap::new();
    let mut files = Vec::new();
    for (i, text) in source.iter().enumerate() {
        let mut types = csharp::Types::new();
        csharp::extract("", text, &mut types).unwrap();
        let (scopes, links) = summarize(&types);
        summaries.insert(
            hashes[i].clone(),
            Summary {
                calls: vec![],
                scopes,
                links,
                method_calls: super::methods::encode(&types).unwrap(),
                names: Default::default(),
            },
        );
        files.push(Member {
            path: paths[i],
            hash: &hashes[i],
            owners: vec![String::new()],
            earlier: None,
            group: String::new(),
        });
    }
    let projects = Projects::default();
    let refresh = |i: usize| {
        let edited = BTreeMap::from([(paths[i].to_owned(), hashes[i].clone())]);
        plan(&files, &summaries, &edited, &projects, &projects)
    };
    let consumer = refresh(1);
    assert_eq!(consumer.dirty, [true, true, false, false, false]);
    assert_eq!(consumer.load(), [true, true, false, true, true]);
    assert_eq!(refresh(4).dirty, [true; 5]);
}
