use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::Path,
};

use crate::{
    csharp::RowState,
    graph::{Flow, Graph, Site},
    index::{self, Scan, Update},
    scope::Scope,
    search::{Hit, Search, compact},
    sql::{Gap, Reader, tables},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};

const APPLICATION_ID: i32 = 0x444D4150; // DMAP
const VERSION: i32 = 1;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Direction {
    Trace,
    Impact,
    Find,
}

pub(crate) enum Rows {
    Paths(Vec<Step>),
    Matches(Vec<Hit>),
}

pub(crate) struct Answer {
    pub rows: Rows,
    // Tables without a definition on the reported paths.
    pub undefined: usize,
    pub excluded: Vec<(String, &'static str)>,
    pub unread: Vec<(String, Gap)>,
}

// Parts of the current SQL files that could not be read.
fn unread(db: &Connection) -> Result<Vec<(String, Gap)>> {
    let mut query = db.prepare(
        "SELECT f.path,u.gaps FROM sql_unread u JOIN files f ON f.hash=u.hash ORDER BY f.path",
    )?;
    let mut rows = query.query([])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        let path: String = row.get(0)?;
        let mut gaps: Vec<Gap> = serde_json::from_slice(row.get_ref(1)?.as_blob()?)?;
        gaps.sort_by_key(|gap| gap.line);
        found.extend(gaps.into_iter().map(|gap| (path.clone(), gap)));
    }
    Ok(found)
}

pub(crate) struct Step {
    pub from: String,
    pub to: Option<String>,
    pub evidence: Site,
    pub reason: String,
    pub confidence: String,
}

fn check_owner(db: &Connection) -> Result<()> {
    let id: i32 = db.pragma_query_value(None, "application_id", |row| row.get(0))?;
    ensure!(
        id == APPLICATION_ID,
        "database does not belong to dominomap"
    );
    Ok(())
}

// Upgrade the original two-table graph in the same transaction as its first index.
fn prepare(db: &Connection, new: bool, root: &str) -> Result<bool> {
    if new {
        db.pragma_update(None, "application_id", APPLICATION_ID)?;
        db.execute_batch(
            "CREATE TABLE nodes (
                id INTEGER PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL,
                file TEXT NOT NULL, line INTEGER NOT NULL
            );
            CREATE TABLE edges (
                from_id INTEGER NOT NULL REFERENCES nodes(id),
                to_id INTEGER REFERENCES nodes(id),
                file TEXT NOT NULL, line INTEGER NOT NULL,
                reason TEXT NOT NULL, confidence TEXT NOT NULL
            );
            CREATE INDEX edges_from ON edges(from_id);
            CREATE INDEX edges_to ON edges(to_id);",
        )?;
    } else {
        check_owner(db)?;
    }
    // Older indexes gain the table before their SQL files are read again.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS sql_unread (
             hash BLOB PRIMARY KEY REFERENCES contents(hash) ON DELETE CASCADE,
             gaps BLOB NOT NULL
         );
         CREATE TABLE IF NOT EXISTS sql_tables (
             hash BLOB PRIMARY KEY REFERENCES contents(hash) ON DELETE CASCADE,
             names BLOB NOT NULL
         ) WITHOUT ROWID",
    )?;
    let version: i32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version == 0 {
        db.execute_batch(
            "ALTER TABLE edges ADD COLUMN flow TEXT NOT NULL DEFAULT '\"Reset\"';
             CREATE TABLE source_root (path TEXT PRIMARY KEY);
             CREATE TABLE contents (hash BLOB PRIMARY KEY, facts BLOB NOT NULL, spans BLOB);
             CREATE TABLE files (path TEXT PRIMARY KEY, hash BLOB NOT NULL REFERENCES contents(hash));
             CREATE INDEX files_by_hash ON files(hash);")?;
        db.execute("INSERT INTO source_root VALUES (?)", [root])?;
        db.pragma_update(None, "user_version", VERSION)?;
        return Ok(true);
    }
    ensure!(version == VERSION, "Unsupported graph version {version}");
    let stored: String = db.query_row("SELECT path FROM source_root", [], |r| r.get(0))?;
    ensure!(
        stored == root,
        "Source root not found in this index. Use a different --db for this root."
    );
    // The reader version in the content key refreshes old C# and SQL entries.
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('contents') WHERE name='spans')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        db.execute("ALTER TABLE contents ADD COLUMN spans BLOB", [])?;
    }
    Ok(false)
}

pub(crate) fn query(
    db: &Path,
    root: &Path,
    direction: Direction,
    term: &str,
    scope: &Scope,
    at: Option<&Site>,
    sql_reader: Reader,
) -> Result<Answer> {
    ensure!(!compact(term).is_empty(), "Empty search term");
    let root = fs::canonicalize(root)
        .with_context(|| format!("Cannot open source root {}", root.display()))?;
    let root_name = root.to_str().context("Non-UTF-8 root")?;
    // Only publish a new database after both indexing and the first lookup succeed.
    let temp = if db.try_exists()? {
        ensure!(
            db.symlink_metadata()?.is_file(),
            "database path is not a regular file"
        );
        check_owner(&Connection::open_with_flags(
            db,
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?)?;
        None
    } else {
        Some(
            tempfile::NamedTempFile::new_in(db.parent().unwrap_or(Path::new(".")))?
                .into_temp_path(),
        )
    };
    let output = temp.as_deref().unwrap_or(db);
    let mut conn = Connection::open_with_flags(output, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .with_context(|| format!("Cannot open database {}", db.display()))?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let reset = prepare(&tx, temp.is_some(), root_name)?;
    let mut scan = Scan {
        search: (direction == Direction::Find).then(|| Search::new(term)),
        sql_reader,
        ..Scan::default()
    };
    if let Some(update) = index::refresh(&tx, &root, reset, scope, &mut scan)? {
        if reset && temp.is_none() {
            // The original schema stored relative evidence paths but no root.
            // Reject a mismatched source set before replacing any old links.
            let missing: bool = tx.query_row(
                "SELECT EXISTS(
                     SELECT file FROM nodes UNION SELECT file FROM edges
                     EXCEPT SELECT path FROM files
                 )",
                [],
                |row| row.get(0),
            )?;
            ensure!(
                !missing,
                "Legacy source paths do not match. Use a different --db for this root."
            );
        }
        match update {
            Update::Full(graph) => sync(&tx, &graph, None, Vec::new())?,
            Update::CSharp {
                graph,
                files,
                sql_ids,
            } => sync(&tx, &graph, Some(&files), sql_ids)?,
            Update::Sql {
                graph,
                mut ids,
                removed,
                renamed,
            } => {
                // Add before removing, so that no row ID is reused.
                let mut insert =
                    tx.prepare("INSERT INTO nodes(kind,name,file,line) VALUES(?,?,?,?)")?;
                for (n, id) in graph.nodes.iter().zip(&mut ids) {
                    if *id == 0 {
                        *id = insert
                            .insert(params![n.kind, n.name, n.site.file, n.site.line])?
                            .try_into()?;
                    }
                }
                for (id, name) in renamed {
                    tx.execute("UPDATE nodes SET name=?2 WHERE id=?1", params![id, name])?;
                }
                remove_nodes(&tx, removed)?;
                sync_edges(&tx, &graph, &ids)?;
            }
        }
    }
    let mut undefined = 0;
    let rows = if let Some(search) = scan.search {
        let hits = search.finish(&tx, &scan.projects)?;
        (!hits.is_empty()).then_some(Rows::Matches(hits))
    } else if let Some(id) = lookup(&tx, direction, term, at)? {
        let (steps, tables) = walk(&tx, direction, id)?;
        undefined = tables;
        Some(Rows::Paths(steps))
    } else {
        None
    };
    let unread = unread(&tx)?;
    // A valid refresh can remove the very button/table being queried. The
    // deletion must survive a missing target, but a failed first import must not.
    let Some(rows) = rows else {
        if !reset {
            tx.commit()?;
        }
        anyhow::bail!(
            "{} not found: {term} | excluded {} | read failures 0{}{}{}",
            direction.kind(),
            scan.excluded.len(),
            index::unread_summary(&unread),
            index::exclusion_details(&scan.excluded),
            index::unread_details(&unread)
        );
    };
    tx.commit()?;
    drop(conn);
    if let Some(temp) = temp {
        temp.persist_noclobber(db)?;
    }
    Ok(Answer {
        rows,
        undefined,
        excluded: scan.excluded,
        unread,
    })
}

impl Direction {
    fn kind(self) -> &'static str {
        match self {
            Self::Trace => "button",
            Self::Impact => "table",
            Self::Find => "match",
        }
    }
}

fn lookup(
    db: &Connection,
    direction: Direction,
    term: &str,
    at: Option<&Site>,
) -> Result<Option<usize>> {
    let kind = direction.kind();
    let key = compact(term);
    // A view and a table without a definition answer to a table name too.
    let kinds = if direction == Direction::Impact {
        "'table','view','undefined'"
    } else {
        "'button'"
    };
    // As for links, dbo.X can mean a definition written without a schema.
    let dbo = (direction == Direction::Impact)
        .then(|| tables::without_dbo(term))
        .flatten()
        .map(compact);
    let mut stmt = db.prepare(&format!(
        "SELECT id,name,file,line,kind FROM nodes WHERE kind IN ({kinds})"
    ))?;
    let mut nodes = stmt.query([])?;
    let mut named = Vec::new();
    let mut assumed = Vec::new();
    while let Some(row) = nodes.next()? {
        let name: String = row.get(1)?;
        let matches = if direction == Direction::Trace {
            compact(&name) == key
                || name
                    .strip_prefix('[')
                    .and_then(|s| s.split_once("] "))
                    .is_some_and(|(_, label)| compact(label) == key)
        } else {
            compact(&name) == key || compact(crate::sql::short_name(&name)) == key
        };
        let list = if matches {
            &mut named
        } else if dbo.as_ref() == Some(&compact(&name)) && row.get_ref(4)?.as_str()? != "undefined"
        {
            &mut assumed
        } else {
            continue;
        };
        let file: String = row.get(2)?;
        let line: usize = row.get(3)?;
        list.push((name, file, line, row.get::<_, usize>(0)?));
    }
    let mut found = if named.is_empty() { assumed } else { named };
    if let Some(site) = at {
        found.retain(|(_, file, line, _)| {
            site.line == *line && crate::scope::relative_key(file).as_ref() == Some(&site.file)
        });
    }
    if found.len() > 1 {
        ensure!(
            direction == Direction::Impact,
            "ambiguous {kind}: {term}. Use find --details and select a location with --at FILE:LINE."
        );
        bail!(
            "ambiguous {kind}: {term}. Choose one of: {}",
            choices(found)
        );
    }
    Ok(found.first().map(|(.., id)| *id))
}

// Arguments that reach each candidate. A table without a definition has no
// location, and its name is its own.
fn choices(mut found: Vec<(String, String, usize, usize)>) -> String {
    let quoted = |text: String| {
        if text.contains(char::is_whitespace) {
            format!("\"{text}\"")
        } else {
            text
        }
    };
    found.sort_by_cached_key(|(name, file, line, _)| {
        (name.to_ascii_lowercase(), file.clone(), *line)
    });
    let choices = found.into_iter().map(|(name, file, line, _)| {
        if file.is_empty() {
            format!("{} (table without definition)", quoted(name))
        } else {
            format!("{} --at {}", quoted(name), quoted(format!("{file}:{line}")))
        }
    });
    choices.collect::<Vec<_>>().join("; ")
}

// Match by source identity rather than vector position: inserting a file early
// in the scan must not renumber unrelated nodes or rewrite their references.
fn sync(
    db: &Connection,
    graph: &Graph,
    files: Option<&HashSet<String>>,
    mut ids: Vec<usize>,
) -> Result<()> {
    // SQL destinations at the front already have persistent IDs. Match the
    // remaining declarations by borrowing graph keys during one ordered scan.
    let start = ids.len();
    ids.resize(graph.nodes.len(), 0);
    let mut removed = Vec::new();
    if db.query_row("SELECT EXISTS(SELECT 1 FROM nodes)", [], |r| {
        r.get::<_, bool>(0)
    })? {
        let mut wanted = HashMap::with_capacity(graph.nodes.len() - start);
        for (i, n) in graph.nodes.iter().enumerate().skip(start) {
            wanted
                .entry((n.kind, n.name.as_str(), n.site.file.as_str(), n.site.line))
                .or_insert_with(Vec::new)
                .push(i);
        }
        let mut get = db.prepare("SELECT kind,name,file,line,id FROM nodes ORDER BY id")?;
        let mut rows = get.query([])?;
        while let Some(row) = rows.next()? {
            let file = row.get_ref(2)?.as_str()?;
            let key = (
                row.get_ref(0)?.as_str()?,
                row.get_ref(1)?.as_str()?,
                file,
                row.get(3)?,
            );
            if let Some(&slot) = wanted
                .get(&key)
                .and_then(|slots| slots.iter().find(|&&i| ids[i] == 0))
            {
                ids[slot] = row.get(4)?;
            } else if files.is_none_or(|scope| scope.contains(file)) {
                removed.push(row.get::<_, usize>(4)?);
            }
        }
    }
    let mut insert = db.prepare("INSERT INTO nodes(kind,name,file,line) VALUES(?,?,?,?)")?;
    for (n, id) in graph.nodes.iter().zip(&mut ids).skip(start) {
        if *id == 0 {
            ensure!(
                files.is_none() || n.dirty,
                "Missing cached method destination"
            );
            *id = insert
                .insert(params![n.kind, n.name, n.site.file, n.site.line])?
                .try_into()?;
        }
    }
    remove_nodes(db, removed)?;
    sync_edges(db, graph, &ids)
}

fn remove_nodes(db: &Connection, ids: impl IntoIterator<Item = usize>) -> Result<()> {
    let mut edges = db.prepare("DELETE FROM edges WHERE from_id=?1 OR to_id=?1")?;
    let mut nodes = db.prepare("DELETE FROM nodes WHERE id=?")?;
    for id in ids {
        edges.execute([id])?;
        nodes.execute([id])?;
    }
    Ok(())
}

fn sync_edges(db: &Connection, graph: &Graph, ids: &[usize]) -> Result<()> {
    let mut old = HashMap::new();
    let mut read = db.prepare(
        "SELECT rowid,to_id,file,line,reason,confidence,flow FROM edges WHERE from_id=?",
    )?;
    for (slot, n) in graph.nodes.iter().enumerate() {
        if !n.dirty {
            continue;
        }
        let from = ids[slot];
        let keep = graph.retained_calls.get(&slot);
        let mut rows = read.query([from])?;
        while let Some(r) = rows.next()? {
            if let Some(siblings) = keep {
                let line: usize = r.get(3)?;
                let reason = r.get_ref(4)?.as_str()?;
                if siblings
                    .iter()
                    .any(|(at, prefix)| *at == line && reason.starts_with(prefix))
                {
                    continue;
                }
            }
            let k = (
                from,
                r.get::<_, Option<usize>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, usize>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            );
            old.entry(k)
                .or_insert_with(Vec::new)
                .push(r.get::<_, i64>(0)?);
        }
    }
    let mut link = db.prepare(
        "INSERT INTO edges(from_id,to_id,file,line,reason,confidence,flow) VALUES(?,?,?,?,?,?,?)",
    )?;
    for edge in &graph.edges {
        let k = (
            ids[edge.from],
            edge.to.map(|to| ids[to]),
            edge.evidence.file.clone(),
            edge.evidence.line,
            edge.reason.clone(),
            edge.confidence.to_owned(),
            serde_json::to_string(&edge.flow)?,
        );
        if old.get_mut(&k).and_then(Vec::pop).is_none() {
            link.execute(params![k.0, k.1, k.2, k.3, k.4, k.5, k.6])?;
        }
    }
    let mut delete = db.prepare("DELETE FROM edges WHERE rowid=?")?;
    for id in old.into_values().flatten() {
        delete.execute([id])?;
    }
    Ok(())
}

// For a reverse query, follow forwarded parameters back to the callers that
// supplied them. A state from one caller must never select a sibling's write.
fn suppliers(db: &Connection, id: usize, required: RowState) -> Result<(bool, bool)> {
    let mut todo = vec![id];
    let mut seen = HashSet::new();
    let (mut known, mut unknown) = (false, false);
    let mut incoming = db.prepare("SELECT from_id,flow FROM edges WHERE to_id=?")?;
    while let Some(id) = todo.pop() {
        if !seen.insert(id) {
            continue;
        }
        let mut rows = incoming.query([id])?;
        let mut found = false;
        while let Some(row) = rows.next()? {
            found = true;
            match serde_json::from_str::<Flow>(&row.get::<_, String>(1)?)? {
                Flow::Known(state) => known |= state == required,
                Flow::Forward => todo.push(row.get(0)?),
                _ => unknown = true,
            }
        }
        if !found {
            unknown = true;
        }
    }
    Ok((known, unknown))
}

// The steps from `root`, and how many tables without a definition they reach.
fn walk(connection: &Connection, direction: Direction, root: usize) -> Result<(Vec<Step>, usize)> {
    let trace = direction == Direction::Trace;
    let mut undefined = HashSet::new();
    let mut frontier = VecDeque::from([(root, None)]);
    let mut visited = HashSet::new();
    let mut emitted = HashSet::new();
    let mut steps = Vec::new();
    let mut lookup = connection.prepare("SELECT kind,name,file,line FROM nodes WHERE id=?")?;
    // Equal names can have different declaration sites. Insertion order
    // depends on edit history and must not decide which branch is visited first.
    let mut links = connection.prepare(if trace {
        "SELECT e.rowid, e.to_id, n.name, e.file,e.line,e.reason,e.confidence,e.flow
         FROM edges e LEFT JOIN nodes n ON n.id=e.to_id WHERE e.from_id=?
         ORDER BY e.file,e.line,e.reason,n.name,n.file,n.line,e.confidence,e.flow"
    } else {
        "SELECT e.rowid, e.from_id, n.name, e.file,e.line,e.reason,e.confidence,e.flow
         FROM edges e JOIN nodes n ON n.id=e.from_id WHERE e.to_id=?
         ORDER BY e.file,e.line,n.name,e.reason,n.file,n.line,e.confidence,e.flow"
    })?;
    while let Some((id, state)) = frontier.pop_front() {
        if !visited.insert((id, state)) {
            continue;
        }
        let (kind, name, site) = lookup.query_row([id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                Site {
                    file: row.get(2)?,
                    line: row.get(3)?,
                },
            ))
        })?;
        if kind == "undefined" {
            undefined.insert(id);
        }
        let mut rows = links.query([id])?;
        let mut matched = false;
        while let Some(row) = rows.next()? {
            let next: Option<usize> = row.get(1)?;
            let flow: Flow = serde_json::from_str(&row.get::<_, String>(7)?)?;
            let mut confidence: String = row.get(6)?;
            let context = match (trace, flow) {
                (_, Flow::Reset) => None,
                (true, Flow::Known(s)) => Some(s),
                (true, Flow::Forward) => state,
                (true, Flow::Requires(s)) => {
                    if state.is_some_and(|actual| actual != s) {
                        continue;
                    }
                    if state.is_none() && next.is_some() {
                        confidence = "inferred".into();
                    }
                    None
                }
                (false, Flow::Known(s)) => {
                    if state.is_some_and(|needed| needed != s) {
                        continue;
                    }
                    None
                }
                (false, Flow::Forward | Flow::Requires(_)) => {
                    let needed = if let Flow::Requires(s) = flow {
                        Some(s)
                    } else {
                        state
                    };
                    if let (Some(upstream), Some(required)) = (next, needed) {
                        let (known, unknown) = suppliers(connection, upstream, required)?;
                        if !known && !unknown {
                            continue;
                        }
                        if !known && matches!(flow, Flow::Requires(_)) {
                            confidence = "inferred".into();
                        }
                    }
                    needed
                }
            };
            matched = true;
            if let Some(next) = next {
                frontier.push_back((next, context));
            }
            // The same conditional edge can be reached by both a known and
            // an unfiltered caller. Preserve the evidence for each case.
            if !emitted.insert((row.get::<_, i64>(0)?, confidence.clone())) {
                continue;
            }
            let mut reason: String = row.get(5)?;
            if confidence == "inferred" && matches!(flow, Flow::Requires(_)) {
                reason.push_str(" (row state unknown)");
            }
            steps.push(Step {
                from: name.clone(),
                to: row.get(2)?,
                evidence: Site {
                    file: row.get(3)?,
                    line: row.get(4)?,
                },
                reason,
                confidence,
            });
        }
        let end = if trace {
            matches!(kind.as_str(), "table" | "view" | "undefined")
        } else {
            kind == "button"
        };
        if !matched && !end && kind != "evidence" {
            let reason = match (trace, kind.as_str()) {
                (false, "view") => {
                    "No matching upstream reference found in the scanned sources | view content not analyzed"
                }
                (false, _) => "No matching upstream reference found in the scanned sources",
                (true, "procedure") => "No table access or procedure call found in this procedure",
                _ => "No matching outgoing call or row command found in the scanned sources",
            };
            steps.push(Step {
                from: name,
                to: None,
                evidence: site,
                reason: reason.into(),
                confidence: "unresolved".into(),
            });
        }
    }
    Ok((steps, undefined.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{Edge, Node};

    // Both kinds of refresh give the same rows, so only the update itself
    // shows that an edit did not compare the whole graph.
    #[test]
    fn an_ordinary_sql_edit_stays_partial() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("sources");
        fs::create_dir(&root)?;
        fs::write(
            root.join("Keep.sql"),
            "CREATE PROC dbo.Keep AS SELECT id FROM Orders;",
        )?;
        fs::write(root.join("Edit.sql"), "CREATE PROC dbo.Edit AS SELECT 1;")?;
        let db = dir.path().join("map.sqlite3");
        let read = || {
            let (scope, reader) = (Scope::default(), Reader::default());
            query(
                &db,
                &root,
                Direction::Impact,
                "Orders",
                &scope,
                None,
                reader,
            )
        };
        read()?;
        // Add a table, move an unchanged reference to a schema and back, and
        // drop the last reference.
        for body in [
            "SELECT id FROM New;",
            "SELECT id FROM sales.Orders;",
            "SELECT id FROM Orders;",
            "SELECT 1;",
        ] {
            fs::write(
                root.join("Edit.sql"),
                format!("CREATE PROC dbo.Edit AS {body}"),
            )?;
            let mut connection = Connection::open(&db)?;
            let transaction = connection.transaction()?;
            let update = index::refresh(
                &transaction,
                &fs::canonicalize(&root)?,
                false,
                &Scope::default(),
                &mut Scan::default(),
            )?;
            assert!(matches!(update, Some(Update::Sql { .. })), "{body}");
            drop(transaction);
            drop(connection);
            read()?;
        }
        Ok(())
    }

    #[test]
    fn persists_the_same_evidence_for_both_directions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("map.sqlite3");
        let graph = Graph {
            nodes: vec![
                Node {
                    dirty: true,
                    kind: "button",
                    name: "Save".into(),
                    site: Site {
                        file: "Form.cs".into(),
                        line: 2,
                    },
                },
                Node {
                    dirty: true,
                    kind: "table",
                    name: "dbo.Item".into(),
                    site: Site {
                        file: "Item.sql".into(),
                        line: 1,
                    },
                },
            ],
            edges: vec![Edge {
                flow: Flow::Reset,
                from: 0,
                to: Some(1),
                evidence: Site {
                    file: "Store.sql".into(),
                    line: 4,
                },
                confidence: "confirmed",
                reason: "INSERT".into(),
            }],
            ..Graph::default()
        };

        let connection = Connection::open(&db)?;
        prepare(&connection, true, "test")?;
        sync(&connection, &graph, None, Vec::new())?;
        let button = lookup(&connection, Direction::Trace, "Save", None)?.unwrap();
        let (trace, _) = walk(&connection, Direction::Trace, button)?;
        assert_eq!(trace[0].to.as_deref(), Some("dbo.Item"));
        drop(connection);
        let connection = Connection::open(&db)?;
        let table = lookup(&connection, Direction::Impact, "item", None)?.unwrap();
        let (impact, _) = walk(&connection, Direction::Impact, table)?;
        assert_eq!(impact[0].to.as_deref(), Some("Save"));
        assert_eq!(impact[0].evidence.file, trace[0].evidence.file);
        assert_eq!(impact[0].evidence.line, trace[0].evidence.line);

        let unrelated = dir.path().join("other.sqlite3");
        let other = Connection::open(&unrelated)?;
        other
            .execute_batch("CREATE TABLE items(value TEXT); INSERT INTO items VALUES ('keep');")?;
        assert!(
            query(
                &unrelated,
                dir.path(),
                Direction::Trace,
                "Save",
                &Scope::default(),
                None,
                Reader::Legacy
            )
            .is_err()
        );
        let value: String = other.query_row("SELECT value FROM items", [], |row| row.get(0))?;
        assert_eq!(value, "keep");
        Ok(())
    }
}
