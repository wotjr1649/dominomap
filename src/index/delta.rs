//! SQL body edits and deletions cannot introduce a new destination if every
//! surviving declaration has the same identity. Check this before writing edges.
//! Tables without a definition follow the references, so they are settled here.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::Result;
use rusqlite::{Connection, Statement};

use super::{Facts, Update};
use crate::{
    graph::{Graph, Site, SqlTargets},
    sql::{Procedure, SqlFacts, short_name, tables},
};

// A table, view or table without a definition that the database already has.
struct Table {
    id: usize,
    name: String,
    defined: bool,
}

fn folded(name: &str) -> String {
    short_name(name).to_ascii_lowercase()
}

fn sql_facts(read: &mut Statement<'_>, key: impl rusqlite::ToSql) -> Result<Option<SqlFacts>> {
    let mut rows = read.query([key])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    Ok(match serde_json::from_slice(row.get_ref(0)?.as_blob()?)? {
        Facts::Sql(facts) => Some(facts),
        _ => None,
    })
}

// Read the current facts of the files not read yet.
fn load(
    read: &mut Statement<'_>,
    paths: &HashSet<String>,
    files: &mut BTreeMap<String, SqlFacts>,
) -> Result<bool> {
    for path in paths {
        if !files.contains_key(path) {
            let Some(facts) = sql_facts(read, path)? else {
                return Ok(false);
            };
            files.insert(path.clone(), facts);
        }
    }
    Ok(true)
}

// The nodes to add, remove and rename so that the tables without a definition
// are those of a new database.
#[derive(Default)]
struct Tables {
    added: Vec<String>,
    removed: HashSet<usize>,
    renamed: Vec<(usize, String)>,
}

// Only the last parts in `check` can differ. Where the set of tables bearing one
// changes, unchanged files that name it are added to `affected`.
fn settle(
    db: &Connection,
    check: &BTreeSet<String>,
    known: &HashMap<String, Vec<Table>>,
    deleted: &HashSet<String>,
    affected: &mut HashSet<String>,
) -> Result<Tables> {
    let mut found = Tables::default();
    if check.is_empty() {
        return Ok(found);
    }
    let mut spellings = HashMap::<String, Vec<String>>::new();
    let mut query = db.prepare("SELECT t.names FROM files f JOIN sql_tables t ON t.hash=f.hash")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        for name in serde_json::from_slice::<Vec<String>>(row.get_ref(0)?.as_blob()?)? {
            let short = folded(&name);
            if check.contains(&short) {
                spellings.entry(short).or_default().push(name);
            }
        }
    }
    let mut callers =
        db.prepare("SELECT n.file FROM edges e JOIN nodes n ON n.id=e.from_id WHERE e.to_id=?")?;
    for short in check {
        let tables = known.get(short).map(Vec::as_slice).unwrap_or_default();
        let defined = tables
            .iter()
            .filter(|table| table.defined)
            .map(|table| table.name.to_ascii_lowercase())
            .collect();
        let mut wanted = tables::undefined(
            &defined,
            spellings
                .get(short)
                .into_iter()
                .flatten()
                .map(String::as_str),
        );
        let mut moved = false;
        for table in tables.iter().filter(|table| !table.defined) {
            match wanted.remove(&table.name.to_ascii_lowercase()) {
                Some(name) if name == table.name => {}
                Some(name) => found.renamed.push((table.id, name.to_owned())),
                None => {
                    moved = true;
                    found.removed.insert(table.id);
                }
            }
        }
        moved |= !wanted.is_empty();
        found.added.extend(wanted.into_values().map(str::to_owned));
        // An unqualified reference follows every table that bears its name.
        if moved {
            for table in tables {
                let mut rows = callers.query([table.id])?;
                while let Some(row) = rows.next()? {
                    let path = row.get_ref(0)?.as_str()?;
                    if !deleted.contains(path) {
                        affected.insert(path.to_owned());
                    }
                }
            }
        }
    }
    Ok(found)
}

pub(super) fn sql_update(
    db: &Connection,
    previous: &BTreeMap<String, Vec<u8>>,
    deleted: &HashSet<String>,
) -> Result<Option<Update>> {
    let edited: HashSet<String> = previous
        .keys()
        .filter(|path| !deleted.contains(*path))
        .cloned()
        .collect();
    let mut affected = edited.clone();
    let mut removed = Vec::new();
    // Last parts of the names whose set of tables can differ after this refresh.
    let mut check = BTreeSet::new();
    if !deleted.is_empty() {
        // Before removing any edge, include every surviving SQL caller that
        // could lose a candidate, including inferred links and self-joins.
        let mut nodes = db.prepare("SELECT id,file,kind,name FROM nodes")?;
        let mut rows = nodes.query([])?;
        let mut callers = db.prepare(
            "SELECT n.kind,n.file FROM edges e JOIN nodes n ON n.id=e.from_id WHERE e.to_id=?",
        )?;
        while let Some(row) = rows.next()? {
            if !deleted.contains(row.get_ref(1)?.as_str()?) {
                continue;
            }
            // Another file may restate the view, which has one node.
            if row.get_ref(2)?.as_str()? == "view" {
                return Ok(None);
            }
            let id: usize = row.get(0)?;
            removed.push(id);
            if row.get_ref(2)?.as_str()? == "table" {
                check.insert(folded(row.get_ref(3)?.as_str()?));
            }
            let mut incoming = callers.query([id])?;
            while let Some(caller) = incoming.next()? {
                if caller.get_ref(0)?.as_str()? != "procedure" {
                    // Adapter binding also depends on C# and project facts.
                    return Ok(None);
                }
                let path = caller.get_ref(1)?.as_str()?;
                if !deleted.contains(path) {
                    affected.insert(path.to_owned());
                }
            }
        }
    }

    let mut current =
        db.prepare("SELECT c.facts FROM files f JOIN contents c ON c.hash=f.hash WHERE f.path=?")?;
    let mut files = BTreeMap::new();
    if !load(&mut current, &affected, &mut files)? {
        return Ok(None);
    }
    // Names written before and after the edit. The old contents are still stored.
    let mut old = db.prepare("SELECT facts FROM contents WHERE hash=?")?;
    let mut before = BTreeSet::new();
    for hash in previous.values() {
        let Some(facts) = sql_facts(&mut old, hash)? else {
            return Ok(None);
        };
        before.extend(facts.table_names().into_iter().map(str::to_owned));
    }
    let after: BTreeSet<String> = edited
        .iter()
        .flat_map(|path| files[path].table_names())
        .map(str::to_owned)
        .collect();
    check.extend(before.symmetric_difference(&after).map(|name| folded(name)));

    let mut known = HashMap::<String, Vec<Table>>::new();
    let mut nodes = db.prepare(
        "SELECT id,kind,name,file FROM nodes WHERE kind IN ('table','view','undefined') ORDER BY id",
    )?;
    let mut rows = nodes.query([])?;
    while let Some(row) = rows.next()? {
        if deleted.contains(row.get_ref(3)?.as_str()?) {
            continue;
        }
        let name: String = row.get(2)?;
        known.entry(folded(&name)).or_default().push(Table {
            id: row.get(0)?,
            defined: row.get_ref(1)?.as_str()? != "undefined",
            name,
        });
    }
    // A file read again can name a table that has no node although no name
    // changed, as in a database from an earlier build.
    let mut written = HashMap::<String, Vec<&str>>::new();
    for name in files.values().flat_map(SqlFacts::table_names) {
        written.entry(folded(name)).or_default().push(name);
    }
    for (short, names) in written {
        let tables = known.get(&short).map(Vec::as_slice).unwrap_or_default();
        let defined = tables
            .iter()
            .filter(|table| table.defined)
            .map(|table| table.name.to_ascii_lowercase())
            .collect();
        // A name without a schema also has its node when a schema names it.
        if tables::undefined(&defined, names).keys().any(|key| {
            !tables.iter().any(|table| {
                !table.defined && (*key == short || table.name.eq_ignore_ascii_case(key))
            })
        }) {
            check.insert(short);
        }
    }
    let changes = settle(db, &check, &known, deleted, &mut affected)?;
    if !load(&mut current, &affected, &mut files)? {
        return Ok(None);
    }

    let mut declarations = HashMap::new();
    let mut wanted = HashSet::new();
    for (path, facts) in &files {
        for (kind, (name, line)) in facts
            .tables
            .iter()
            .map(|table| ("table", table))
            .chain(facts.views.iter().map(|view| ("view", view)))
        {
            if declarations
                .insert((path.clone(), kind, name.clone(), *line), None)
                .is_some()
            {
                return Ok(None);
            }
        }
        for proc in &facts.procedures {
            if declarations
                .insert(
                    (path.clone(), "procedure", proc.name.clone(), proc.line),
                    Some(proc),
                )
                .is_some()
            {
                return Ok(None);
            }
            for name in proc
                .accesses
                .iter()
                .map(|a| a.table.as_str())
                .chain(proc.executions.iter().filter_map(|e| e.target.as_deref()))
            {
                wanted.insert(folded(name));
            }
        }
    }

    // Stream existing declarations once. The short-name filter is only a
    // superset. The normal graph resolver still checks object kind and scope.
    let mut graph = Graph::default();
    let mut ids = Vec::new();
    let mut targets = SqlTargets::default();
    let mut bodies: Vec<(usize, &Procedure)> = Vec::new();
    let renamed: HashMap<usize, &str> = changes
        .renamed
        .iter()
        .map(|(id, name)| (*id, name.as_str()))
        .collect();
    let mut nodes = db.prepare(
        "SELECT id,kind,name,file,line FROM nodes
         WHERE kind IN ('table','view','undefined','procedure') ORDER BY id",
    )?;
    let mut rows = nodes.query([])?;
    while let Some(row) = rows.next()? {
        let id: usize = row.get(0)?;
        let file = row.get_ref(3)?.as_str()?;
        if deleted.contains(file) || changes.removed.contains(&id) {
            continue;
        }
        let dirty = affected.contains(file);
        let stored = row.get_ref(2)?.as_str()?;
        let name = renamed.get(&id).copied().unwrap_or(stored);
        if !dirty && !wanted.contains(&folded(name)) {
            continue;
        }
        let kind = match row.get_ref(1)?.as_str()? {
            "table" => "table",
            "view" => "view",
            "undefined" => "undefined",
            _ => "procedure",
        };
        let line = row.get(4)?;
        let node = graph.node(kind, name.into(), Site::new(file, line), dirty);
        ids.push(id);
        let target = if kind == "procedure" { kind } else { "table" };
        targets.insert(target, name, node);
        if dirty {
            let Some(body) = declarations.remove(&(file.to_owned(), kind, name.to_owned(), line))
            else {
                return Ok(None);
            };
            if let Some(proc) = body {
                bodies.push((node, proc));
            }
        }
    }
    if !declarations.is_empty() {
        // Even a single addition can turn a previously unresolved name into
        // a match. The full path rechecks both old and new names.
        return Ok(None);
    }
    for name in &changes.added {
        let node = graph.node("undefined", name.clone(), Site::new("", 0), false);
        ids.push(0);
        targets.insert("table", name, node);
    }
    for (node, proc) in bodies {
        let file = graph.nodes[node].site.file.clone();
        graph.sql_body(&targets, node, &file, proc);
    }
    removed.extend(changes.removed);
    Ok(Some(Update::Sql {
        graph,
        ids,
        removed,
        renamed: changes.renamed,
    }))
}
