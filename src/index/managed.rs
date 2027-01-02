//! Select old and new project groups, then narrow the work to classes.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::{Result, bail};
use rusqlite::{Connection, Statement, params};
use serde::{Deserialize, Serialize};

use super::{Changed, Facts, Update, merge_types};
use crate::{
    csharp::{
        self,
        lookup::{Declarations, Scopes, namespace_of},
    },
    graph::{
        Classes, Graph, Site, SqlTargets, constructions, leading, method_names, receiver_type,
    },
    project::{Projects, path_key},
    sql::{command_name, short_name},
};

mod classes;
mod methods;
mod signatures;

pub(super) struct Summary {
    calls: Vec<String>,
    // The directives that the classes in `links` see.
    scopes: Scopes,
    links: Vec<classes::Links>,
    method_calls: Vec<u8>,
    names: Names,
}

// Names that decide which unknown receivers and base constructors are reported.
#[derive(Default, Deserialize, Serialize)]
struct Names {
    declared: Vec<String>,
    // Called here on a receiver that no part of the class can type by itself.
    // `base T` marks a class `T` that calls `base(...)`.
    unknown: Vec<String>,
    // Fields and properties, as (class, member).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    typed: Vec<(String, String)>,
    // Calls as (class, receiver, method) that another part's member can type.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    open: Vec<(String, String, String)>,
    // The file declares `InternalsVisibleTo`. Rows of an older reader lack this
    // name, which sends the refresh to a full comparison before it reads any
    // other facts of theirs.
    #[serde(rename = "f4")]
    friend: bool,
}

fn names(types: &csharp::Types) -> Names {
    let mut declared: Vec<_> =
        method_names(types.iter().map(|(name, class)| (name.as_str(), class)))
            .into_iter()
            .collect();
    declared.sort_unstable();
    let mut unknown = Vec::new();
    let mut open = Vec::new();
    let mut typed = Vec::new();
    for (owner, class) in types {
        let owner = csharp::plain(owner);
        // Only a partial class takes members from another file.
        if class.partial {
            let members = class.fields.keys().chain(class.properties.keys());
            typed.extend(members.map(|member| (owner.to_owned(), member.clone())));
        }
        for call in class.methods.iter().flat_map(|m| &m.calls) {
            // A cast to a type outside the sources is reported only where a
            // scanned method has the called name, as for an unknown receiver.
            if call.construction || (receiver_type(owner, class, call).is_some() && !call.cast) {
                continue;
            }
            let bare = !call.hidden && !call.receiver.contains('.');
            if class.partial && call.local_type.is_none() && bare {
                open.push((owner.to_owned(), call.receiver.clone(), call.name.clone()));
            } else {
                unknown.push(call.name.clone());
            }
        }
    }
    open.sort_unstable();
    open.dedup();
    unknown.extend(
        types
            .iter()
            .filter(|(_, class)| {
                class
                    .methods
                    .iter()
                    .flat_map(|m| &m.calls)
                    .any(|call| call.construction && call.receiver == "base")
            })
            .map(|(owner, _)| format!("base {}", csharp::base_name(owner))),
    );
    unknown.sort_unstable();
    unknown.dedup();
    Names {
        declared,
        unknown,
        typed,
        open,
        friend: types.contains_key(csharp::FRIEND),
    }
}

impl Summary {
    // Each declared type, as `Declarations` takes it.
    fn declarations(&self) -> impl Iterator<Item = (&str, bool, bool)> {
        (self.links.iter()).map(|links| (links.name.as_str(), links.public, links.file_local))
    }

    fn declares_like(&self, other: &Self) -> bool {
        self.names.friend == other.names.friend && self.declarations().eq(other.declarations())
    }
}

pub(super) struct Cache<'db> {
    calls: Statement<'db>,
    links: Statement<'db>,
    signatures: Statement<'db>,
    methods: Statement<'db>,
    names: Statement<'db>,
}

impl<'db> Cache<'db> {
    pub(super) fn new(db: &'db Connection) -> Result<Self> {
        Ok(Self {
            calls: db
                .prepare("INSERT OR IGNORE INTO csharp_constructors(hash,names) VALUES(?,?)")?,
            links: db.prepare("INSERT OR IGNORE INTO csharp_classes(hash,links) VALUES(?,?)")?,
            signatures: db
                .prepare("INSERT OR IGNORE INTO csharp_signatures(hash,signatures) VALUES(?,?)")?,
            methods: db
                .prepare("INSERT OR IGNORE INTO csharp_method_calls(hash,calls) VALUES(?,?)")?,
            names: db.prepare("INSERT OR IGNORE INTO csharp_names(hash,names) VALUES(?,?)")?,
        })
    }

    pub(super) fn remember(&mut self, hash: &[u8], types: &csharp::Types) -> Result<Summary> {
        let mut calls: Vec<_> = constructions(types.values()).into_iter().collect();
        calls.sort_unstable();
        let (scopes, links) = classes::summarize(types);
        self.calls
            .execute(params![hash, serde_json::to_vec(&calls)?])?;
        self.links
            .execute(params![hash, serde_json::to_vec(&(&scopes, &links))?])?;
        self.signatures
            .execute(params![hash, signatures::encode(types)?])?;
        let method_calls = methods::encode(types)?;
        self.methods.execute(params![hash, method_calls])?;
        let names = names(types);
        self.names
            .execute(params![hash, serde_json::to_vec(&names)?])?;
        Ok(Summary {
            calls,
            scopes,
            links,
            method_calls,
            names,
        })
    }
}

fn types(read: &mut Statement<'_>, hash: &[u8]) -> Result<csharp::Types> {
    let facts: Facts = read.query_row([hash], |row| {
        Ok(serde_json::from_slice(row.get_ref(0)?.as_blob()?))
    })??;
    let Facts::CSharp(types) = facts else {
        bail!("Expected C# source facts")
    };
    Ok(types)
}

// A missing row in any summary table triggers backfill on older indexes.
fn summaries<'a>(
    db: &Connection,
    hashes: impl Iterator<Item = &'a Vec<u8>>,
) -> Result<HashMap<Vec<u8>, Summary>> {
    let mut all = HashMap::<Vec<u8>, Summary>::new();
    let mut cached = db.prepare(
        "SELECT c.hash,c.names,k.links,n.names FROM csharp_constructors c
                                 JOIN csharp_classes k ON k.hash=c.hash
                                 JOIN csharp_signatures s ON s.hash=c.hash
                                 JOIN csharp_names n ON n.hash=c.hash",
    )?;
    let mut rows = cached.query([])?;
    while let Some(row) = rows.next()? {
        let (scopes, links) = serde_json::from_slice(row.get_ref(2)?.as_blob()?)?;
        all.insert(
            row.get(0)?,
            Summary {
                calls: serde_json::from_slice(row.get_ref(1)?.as_blob()?)?,
                scopes,
                links,
                method_calls: Vec::new(),
                names: serde_json::from_slice(row.get_ref(3)?.as_blob()?)?,
            },
        );
    }
    // One scan instead of a random lookup per file and then another query
    // per candidate caller. Decode payloads only for changed declarations.
    let mut methods = db.prepare("SELECT hash,calls FROM csharp_method_calls")?;
    let mut rows = methods.query([])?;
    while let Some(row) = rows.next()? {
        if let Some(summary) = all.get_mut(row.get_ref(0)?.as_blob()?) {
            summary.method_calls = row.get(1)?;
        }
    }
    let mut read = db.prepare("SELECT facts FROM contents WHERE hash=?")?;
    let mut cache = Cache::new(db)?;
    for hash in hashes {
        if all.get(hash).is_none_or(|s| s.method_calls.is_empty()) {
            let summary = cache.remember(hash, &types(&mut read, hash)?)?;
            all.insert(hash.clone(), summary);
        }
    }
    Ok(all)
}

struct Member<'a> {
    path: &'a str,
    hash: &'a Vec<u8>,
    owners: Vec<String>,
    earlier: Option<Vec<String>>,
    group: String,
}

#[derive(Default)]
struct Groups {
    neighbors: HashMap<String, Vec<String>>,
    selected: HashSet<String>,
}

impl Groups {
    fn connect(&mut self, a: &str, b: &str) {
        let (a, b) = (path_key(a), path_key(b));
        self.neighbors.entry(a.clone()).or_default().push(b.clone());
        self.neighbors.entry(b).or_default().push(a);
    }

    fn expand(&mut self) {
        let mut todo: Vec<_> = self.selected.iter().cloned().collect();
        while let Some(id) = todo.pop() {
            for neighbor in self.neighbors.remove(&id).unwrap_or_default() {
                if self.selected.insert(neighbor.clone()) {
                    todo.push(neighbor);
                }
            }
        }
    }
}

pub(super) fn update(
    db: &Connection,
    previous: &BTreeMap<String, Vec<u8>>,
    deleted: &HashSet<String>,
    before: Option<&Projects>,
    projects: &Projects,
) -> Result<Option<Update>> {
    let mut groups = Groups::default();
    for (a, b) in projects
        .links()
        .chain(before.into_iter().flat_map(Projects::links))
    {
        groups.connect(&a, b);
    }
    let old = before.unwrap_or(projects);
    let mut paths = db
        .prepare("SELECT path,hash FROM files WHERE path LIKE '%.cs' ORDER BY path")?
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    for (path, hash) in previous {
        if path.to_ascii_lowercase().ends_with(".csproj") {
            groups.selected.insert(path_key(path));
        } else if deleted.contains(path) {
            paths.insert(path.clone(), hash.clone());
        }
    }
    // An older reader stored these facts, so even methods with equal facts can
    // have other links now. Compare the whole graph.
    let mut known = db.prepare("SELECT names FROM csharp_names WHERE hash=?")?;
    for (path, hash) in previous {
        if path.to_ascii_lowercase().ends_with(".cs") {
            let mut rows = known.query([hash])?;
            let Some(row) = rows.next()? else {
                return Ok(None);
            };
            if serde_json::from_slice::<Names>(row.get_ref(0)?.as_blob()?).is_err() {
                return Ok(None);
            }
        }
    }
    let summaries = summaries(
        db,
        paths.values().chain(
            previous
                .iter()
                .filter(|(p, _)| p.to_ascii_lowercase().ends_with(".cs"))
                .map(|(_, hash)| hash),
        ),
    )?;
    let mut old_calls = HashSet::new();
    let mut calls = HashSet::new();
    let mut old_names = HashSet::new();
    let mut names = HashSet::new();
    let mut unknown = HashSet::new();
    let mut typed = HashSet::new();
    let mut open = Vec::new();
    let mut declared = Declarations::default();
    let mut before_declared = Declarations::default();
    let mut old_friends = old.friends().clone();
    let mut friends = BTreeSet::new();
    let mut old_namespaces = HashSet::new();
    let mut namespaces = HashSet::new();
    let mut membership = Vec::new();
    // Where no edit can change what the files declare, the earlier namespaces,
    // declarations and friends equal the current ones. They are then not built:
    // an ordinary body edit would repeat that work for every file.
    let redeclared = before.is_some()
        || previous.iter().any(|(path, earlier)| {
            paths.get(path).is_some_and(|now| {
                deleted.contains(path) || !summaries[earlier].declares_like(&summaries[now])
            })
        });
    for (path, hash) in &paths {
        let owners = if deleted.contains(path) {
            Vec::new()
        } else {
            projects.owners(path)
        };
        let earlier = if before.is_some() || deleted.contains(path) {
            Some(old.owners(path))
        } else {
            None
        };
        let prior = earlier.as_ref().unwrap_or(&owners);
        if !prior.is_empty() {
            let summary = &summaries[previous.get(path).unwrap_or(hash)];
            old_calls.extend(summary.calls.iter().cloned());
            old_names.extend(summary.names.declared.iter().cloned());
            if redeclared {
                if summary.names.friend {
                    old_friends.extend(prior.iter().cloned());
                }
                for links in &summary.links {
                    let namespace = namespace_of(&links.name);
                    old_namespaces.extend(prior.iter().map(|p| (p.clone(), namespace.to_owned())));
                }
                for project in prior {
                    before_declared.add(project, summary.declarations());
                }
            }
        }
        if !owners.is_empty() {
            let summary = &summaries[hash];
            calls.extend(summary.calls.iter().cloned());
            names.extend(summary.names.declared.iter().cloned());
            unknown.extend(summary.names.unknown.iter().cloned());
            if summary.names.friend {
                friends.extend(owners.iter().cloned());
            }
            if redeclared {
                for links in &summary.links {
                    let namespace = namespace_of(&links.name);
                    namespaces.extend(owners.iter().map(|p| (p.clone(), namespace.to_owned())));
                }
            }
            for project in &owners {
                declared.add(project, summary.declarations());
                let members = summary.names.typed.iter();
                typed.extend(members.map(|(class, member)| (project.clone(), class, member)));
            }
            open.extend((summary.names.open.iter()).map(|call| (owners.clone(), call)));
        }
        // A shared file can contribute to multiple partial classes. Join its
        // old and new owners even when the file itself has not changed.
        let Some(first) = owners.first().or_else(|| prior.first()) else {
            continue;
        };
        for other in owners.iter().chain(prior).filter(|id| *id != first) {
            groups.connect(first, other);
        }
        let key = path_key(first);
        if previous.contains_key(path) || prior != &owners {
            groups.selected.insert(key.clone());
        }
        membership.push(Member {
            path,
            hash,
            owners,
            earlier,
            group: key,
        });
    }
    // Constructor bodies are gated by a global set, even across disconnected
    // projects. A change can wake a caller for which no old edge exists.
    if old_calls != calls {
        return Ok(None);
    }
    let mut seeing = projects.clone();
    for project in &friends {
        seeing.befriend(project);
    }
    if redeclared {
        // A namespace that appears or disappears changes what a dotted name or
        // a `using` target means, also where no declared type name changes.
        if old_namespaces != namespaces {
            return Ok(None);
        }
        // So does one that a reference shows or hides, a type that other
        // projects gain or lose sight of, and a new friend. Such edits are rare.
        if before.is_some() {
            let viewers: BTreeSet<_> = (old_namespaces.iter().chain(&namespaces))
                .map(|(project, _)| project.clone())
                .collect();
            if before_declared.visible_namespaces(old, &viewers)
                != declared.visible_namespaces(projects, &viewers)
            {
                return Ok(None);
            }
        }
        if before_declared.access_changed(&declared) || old_friends != *seeing.friends() {
            return Ok(None);
        }
    }
    for (owners, (class, receiver, name)) in open {
        if !(owners.iter()).all(|p| typed.contains(&(p.clone(), class, receiver))) {
            unknown.insert(name.clone());
        }
    }
    // Any part can name the base that a `base(...)` call needs.
    let bases: HashSet<&str> = old_names
        .iter()
        .chain(&names)
        .filter_map(|name| name.strip_prefix("setup ")?.split_once('>'))
        .filter(|(class, _)| unknown.contains(&format!("base {class}")))
        .map(|(_, used)| used)
        .collect();
    // A name that appears or disappears changes what an unknown receiver or an
    // unmatched `base(...)` reports, also in methods and files not edited.
    if old_names.symmetric_difference(&names).any(|name| {
        unknown.contains(name)
            || name
                .strip_prefix("new ")
                .is_some_and(|name| bases.contains(name.trim_end_matches("()")))
    }) {
        return Ok(None);
    }
    // A constructor can gain or lose something to follow through another type,
    // and then its unchanged callers change too.
    let (was, is) = (leading(&old_names), leading(&names));
    if old_names
        .iter()
        .chain(&names)
        .filter_map(|name| name.strip_prefix("setup ").filter(|n| !n.contains('>')))
        .any(|name| was.contains(name) != is.contains(name))
    {
        return Ok(None);
    }
    groups.expand();
    membership.retain(|m| groups.selected.contains(&m.group));
    let mut plan = classes::plan(&membership, &summaries, previous, old, projects);
    let mut changed = Changed {
        code: true,
        ..Changed::default()
    };
    if before.is_none() {
        methods::narrow(
            db,
            &membership,
            previous,
            projects,
            &summaries,
            &mut plan,
            &mut changed,
        )?;
    }
    let load = plan.load();
    // Signatures leave out the directives, which the file's summary holds.
    let scopes: HashMap<&Vec<u8>, Scopes> = (membership.iter().enumerate())
        .filter(|(i, _)| load[*i] && !plan.dirty[*i])
        .map(|(_, member)| (member.hash, summaries[member.hash].scopes.clone()))
        .collect();
    drop(summaries);
    let dirty = plan.dirty;
    let mut files = HashSet::new();
    let mut classes = Classes::new();
    let mut read = db.prepare("SELECT facts FROM contents WHERE hash=?")?;
    let mut signatures = db.prepare("SELECT signatures FROM csharp_signatures WHERE hash=?")?;
    for (i, member) in membership.into_iter().enumerate() {
        if !load[i] {
            continue;
        }
        let Member {
            path, hash, owners, ..
        } = member;
        if dirty[i] {
            files.insert(path.to_owned());
        }
        if !owners.is_empty() {
            let types = if dirty[i] {
                types(&mut read, hash)?
            } else {
                signatures.query_row([hash], |row| {
                    Ok(signatures::decode(
                        row.get_ref(0)?.as_blob()?,
                        &scopes[hash],
                    ))
                })??
            };
            let types = csharp::localize(path, types);
            if !dirty[i] {
                for project in &owners {
                    let names = types.keys().map(|name| csharp::whole(name).into_owned());
                    changed
                        .read_only
                        .extend(names.map(|name| (project.clone(), name)));
                }
            }
            merge_types(&mut classes, path, &owners, types, &declared, &seeing);
        }
    }
    for class in classes.values_mut() {
        class.finish_controls();
    }
    let mut graph = Graph::default();
    let mut targets = SqlTargets::default();
    let mut sql_ids = Vec::new();
    let wanted: HashSet<_> = classes
        .iter()
        .filter(|(key, _)| !changed.read_only.contains(*key))
        .flat_map(|(_, class)| class.commands.values())
        .flat_map(|commands| commands.values())
        .filter_map(|c| c.procedure.as_ref())
        .map(|(name, _)| short_name(&command_name(name)).to_ascii_lowercase())
        .collect();
    if !wanted.is_empty() {
        let mut query =
            db.prepare("SELECT id,name,file,line FROM nodes WHERE kind='procedure' ORDER BY id")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let name = row.get_ref(1)?.as_str()?;
            if wanted.contains(&short_name(name).to_ascii_lowercase()) {
                let site = Site::new(row.get_ref(2)?.as_str()?, row.get(3)?);
                let id = graph.node("procedure", name.to_owned(), site, false);
                targets.insert("procedure", name, id);
                sql_ids.push(row.get(0)?);
            }
        }
    }
    graph.csharp_objects(&classes, &seeing, &changed, &targets, &calls, &names);
    Ok(Some(Update::CSharp {
        graph,
        files,
        sql_ids,
    }))
}
