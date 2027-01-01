//! Resolve the scope of a C# refresh before loading full class bodies.
//! A vertex is a file. Partial declarations join their files, so a write
//! cannot remove a sibling class or a different project view of a shared file.
use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use super::{Member, Summary};
use crate::{csharp, graph::qualified, project::Projects};

#[derive(Serialize, Deserialize)]
pub(super) struct Links {
    name: String,
    receivers: Vec<String>,
    bases: Vec<String>,
}

pub(super) fn summarize(types: &csharp::Types) -> Vec<Links> {
    types
        .iter()
        .map(|(owner, class)| {
            // Keep potential receivers even when no method matched. A partial
            // declaration may hold a field used by a call in a different file.
            let mut receivers: Vec<_> = class
                .fields
                .values()
                .chain(&class.channel)
                .chain(
                    class
                        .methods
                        .iter()
                        .flat_map(|m| &m.calls)
                        .filter_map(|call| call.local_type.as_ref()),
                )
                .filter(|ty| !ty.is_empty())
                .map(|ty| qualified(owner, ty))
                .collect();
            receivers.sort_unstable();
            receivers.dedup();
            Links {
                name: owner.clone(),
                receivers,
                bases: class
                    .bases
                    .iter()
                    .map(|base| qualified(owner, csharp::base_type(base)))
                    .collect(),
            }
        })
        .collect()
}

#[derive(Default)]
struct Relations {
    parts: Vec<usize>,
    receivers: Vec<usize>,
    users: Vec<usize>,
    bases: Vec<usize>,
    derived: Vec<usize>,
}

pub(super) struct Plan {
    pub dirty: Vec<bool>,
    links: Vec<Relations>,
}

fn expand(set: &mut [bool], links: &[Relations], next: impl Fn(&Relations) -> &[usize]) {
    let mut pending: Vec<_> = (0..set.len()).filter(|&id| set[id]).collect();
    while let Some(id) = pending.pop() {
        let file = &links[id];
        for &neighbor in file.parts.iter().chain(next(file)) {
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
    for (id, file) in files.iter().enumerate() {
        let earlier = file.earlier.as_ref().unwrap_or(&file.owners);
        let prior_hash = previous.get(file.path);
        changed[id] = prior_hash.is_some() || earlier != &file.owners;
        let snapshots = [
            (&file.owners, file.hash),
            (earlier, prior_hash.unwrap_or(file.hash)),
        ];
        for (owners, hash) in snapshots.into_iter().take(1 + usize::from(changed[id])) {
            let types = &summaries[hash].links;
            for project in owners {
                for class in types {
                    let owners = declarations.entry(&class.name).or_default();
                    let other = *owners.entry(project).or_insert(id);
                    if other != id {
                        links[id].parts.push(other);
                        links[other].parts.push(id);
                    }
                    sources.push((id, project, class));
                }
            }
        }
    }
    // References are directional. A missing external type is not a shared
    // declaration and must not connect all of its users to each other.
    for (id, project, class) in sources {
        for (names, base) in [(&class.receivers, false), (&class.bases, true)] {
            for name in names {
                let Some(candidates) = declarations.get(name.as_str()) else {
                    continue;
                };
                for (&target, &to) in candidates {
                    let was = old.references(project, target);
                    let visible = current.references(project, target);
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
        }
    }

    // A changed base can alter every descendant's inherited method lookup.
    // A server can also change the reverse link from its WCF contract.
    expand(&mut changed, &links, |r| &r.derived);
    for (id, related) in links.iter().enumerate() {
        if changed[id] {
            dirty[id] = true;
            for &caller in related.users.iter().chain(&related.bases) {
                dirty[caller] = true;
            }
        }
    }
    expand(&mut dirty, &links, |_| &[]);
    Plan { dirty, links }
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
        // Follow their bases for inherited calls, without invalidating co-callers.
        let mut load = self.dirty.clone();
        for (id, related) in links.iter().enumerate() {
            if self.dirty[id] {
                for &target in related.receivers.iter().chain(&related.derived) {
                    load[target] = true;
                }
            }
        }
        expand(&mut load, links, |r| &r.bases);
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
        summaries.insert(
            hashes[i].clone(),
            Summary {
                calls: vec![],
                links: summarize(&types),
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
