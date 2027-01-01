//! SQL body edits and deletions cannot introduce a new destination if every
//! surviving declaration has the same identity. Check this before writing edges.
use std::collections::{HashMap, HashSet};

use anyhow::Result;
use rusqlite::Connection;

use super::{Facts, Update};
use crate::{
    graph::{Graph, Site, SqlTargets},
    sql::{Procedure, short_name},
};

pub(super) fn sql_update(
    db: &Connection,
    mut affected: HashSet<String>,
    deleted: &HashSet<String>,
) -> Result<Option<Update>> {
    let mut removed = Vec::new();
    if !deleted.is_empty() {
        // Before removing any edge, include every surviving SQL caller that
        // could lose a candidate, including inferred links and self-joins.
        let mut nodes = db.prepare("SELECT id,file FROM nodes")?;
        let mut rows = nodes.query([])?;
        let mut callers = db.prepare(
            "SELECT n.kind,n.file FROM edges e JOIN nodes n ON n.id=e.from_id WHERE e.to_id=?",
        )?;
        while let Some(row) = rows.next()? {
            if !deleted.contains(row.get_ref(1)?.as_str()?) {
                continue;
            }
            let id: usize = row.get(0)?;
            removed.push(id);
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
    let mut graph = Graph::default();
    let mut ids = Vec::new();
    if affected.is_empty() {
        return Ok(Some(Update::Sql {
            graph,
            ids,
            removed,
        }));
    }

    let mut query =
        db.prepare("SELECT c.facts FROM files f JOIN contents c ON c.hash=f.hash WHERE f.path=?")?;
    let mut files = Vec::new();
    for path in &affected {
        let mut rows = query.query([path])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let Facts::Sql(facts) = serde_json::from_slice(row.get_ref(0)?.as_blob()?)? else {
            return Ok(None);
        };
        files.push((path.as_str(), facts));
    }

    let mut declarations = HashMap::new();
    let mut wanted = HashSet::new();
    for (path, facts) in &files {
        for (name, line) in &facts.tables {
            if declarations
                .insert(((*path).to_owned(), "table", name.clone(), *line), None)
                .is_some()
            {
                return Ok(None);
            }
        }
        for proc in &facts.procedures {
            if declarations
                .insert(
                    (
                        (*path).to_owned(),
                        "procedure",
                        proc.name.clone(),
                        proc.line,
                    ),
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
                wanted.insert(short_name(name).to_ascii_lowercase());
            }
        }
    }

    // Stream existing declarations once. The short-name filter is only a
    // superset. The normal graph resolver still checks object kind and scope.
    let mut targets = SqlTargets::default();
    let mut bodies: Vec<(usize, &Procedure)> = Vec::new();
    let mut nodes = db.prepare(
        "SELECT id,kind,name,file,line FROM nodes WHERE kind IN ('table','procedure') ORDER BY id",
    )?;
    let mut rows = nodes.query([])?;
    while let Some(row) = rows.next()? {
        let file = row.get_ref(3)?.as_str()?;
        if deleted.contains(file) {
            continue;
        }
        let dirty = affected.contains(file);
        let name = row.get_ref(2)?.as_str()?;
        if !dirty && !wanted.contains(&short_name(name).to_ascii_lowercase()) {
            continue;
        }
        let kind = if row.get_ref(1)?.as_str()? == "table" {
            "table"
        } else {
            "procedure"
        };
        let line = row.get(4)?;
        let id = graph.node(kind, name.into(), Site::new(file, line), dirty);
        ids.push(row.get(0)?);
        targets.insert(kind, name, id);
        if dirty {
            let Some(body) = declarations.remove(&(file.to_owned(), kind, name.to_owned(), line))
            else {
                return Ok(None);
            };
            if let Some(proc) = body {
                bodies.push((id, proc));
            }
        }
    }
    if !declarations.is_empty() {
        // Even a single addition can turn a previously unresolved name into
        // a match. The full path rechecks both old and new names.
        return Ok(None);
    }
    for (id, proc) in bodies {
        let file = graph.nodes[id].site.file.clone();
        graph.sql_body(&targets, id, &file, proc);
    }
    Ok(Some(Update::Sql {
        graph,
        ids,
        removed,
    }))
}
