mod delta;
mod managed;
mod read;

use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::Path,
};

use crate::{
    csharp,
    graph::{Graph, method_names, receiver_type},
    project,
    scope::Scope,
    search::{Search, Span},
    sql,
};

#[derive(Serialize, Deserialize)]
enum Facts {
    CSharp(csharp::Types),
    Sql(sql::SqlFacts),
    Project(project::Project),
}

pub(crate) enum Update {
    Full(Graph),
    CSharp {
        graph: Graph,
        files: HashSet<String>,
        sql_ids: Vec<usize>,
    },
    Sql {
        graph: Graph,
        // Zero marks a node that the database does not have yet.
        ids: Vec<usize>,
        removed: Vec<usize>,
        renamed: Vec<(usize, String)>,
    },
}

impl Facts {
    fn read(file: &str, text: &str, sql_reader: sql::Reader) -> Result<(Self, Vec<Span>)> {
        let lower = file.to_ascii_lowercase();
        if lower.ends_with(".csproj") {
            let project =
                project::extract(text).with_context(|| format!("Cannot analyze {file}"))?;
            Ok((Self::Project(project), vec![]))
        } else if lower.ends_with(".sql") {
            let (sql, spans) = sql_reader
                .extract(text)
                .with_context(|| format!("Cannot analyze {file}"))?;
            Ok((Self::Sql(sql), spans))
        } else {
            let mut types = csharp::Types::new();
            // Paths belong to the file mapping, not a shared content blob.
            let spans = csharp::extract("", text, &mut types)
                .with_context(|| format!("Cannot analyze {file}"))?;
            Ok((Self::CSharp(types), spans))
        }
    }
}

// Track old and new symbol names. A deleted definition can change an unchanged
// caller's resolution just as an added definition can.
#[derive(Default)]
pub(crate) struct Changed {
    pub(crate) read_only: HashSet<(String, String)>,
    // Only simple, single-part classes have a per-method selection.
    methods: HashMap<(String, String), Vec<bool>>,
    // In unchanged callers, only rebind these (receiver type, method) pairs.
    pub(crate) rebind: HashMap<(String, String), HashSet<(String, String)>>,
    classes: HashSet<String>,
    // Method names in changed files. An unknown receiver is reported by name.
    names: HashSet<String>,
    sql: HashSet<String>,
    projects: bool,
}

impl Changed {
    pub fn method(&self, key: &(String, String), index: usize) -> bool {
        self.methods.get(key).is_none_or(|mask| mask[index])
    }

    fn mark(&mut self, facts: &Facts) {
        match facts {
            Facts::Project(_) => self.projects = true,
            Facts::CSharp(types) => {
                self.names.extend(method_names(
                    types.iter().map(|(name, class)| (name.as_str(), class)),
                ));
                for (name, class) in types {
                    self.classes.insert(short(name).into());
                    self.classes.extend(
                        class
                            .methods
                            .iter()
                            .flat_map(|m| &m.calls)
                            .filter(|call| call.construction)
                            .map(|call| call.name.clone()),
                    );
                    // Adding/removing a service also changes its contract's outgoing edge.
                    self.classes
                        .extend(class.bases.iter().map(|b| csharp::base_name(b).to_owned()));
                }
            }
            Facts::Sql(facts) => {
                // Writing or dropping a reference can add, rename or remove a
                // table without a definition, which moves other references.
                for name in facts
                    .tables
                    .iter()
                    .chain(&facts.views)
                    .map(|(name, _)| name.as_str())
                    .chain(facts.procedures.iter().map(|proc| proc.name.as_str()))
                    .chain(facts.table_names())
                {
                    self.sql.insert(sql::short_name(name).to_ascii_lowercase());
                }
            }
        }
    }

    // A reference can move when anything with its last part changes, whatever
    // schema either side wrote.
    pub fn sql(&self, name: &str) -> bool {
        self.sql
            .contains(&sql::short_name(name).to_ascii_lowercase())
    }

    pub fn affects(&self, name: &str, class: &csharp::Class) -> bool {
        let changed = |name: &str| self.classes.contains(short(name));
        self.projects
            || changed(name)
            || class.methods.iter().flat_map(|m| &m.calls).any(|call| {
                self.names.contains(&call.name) && receiver_type(name, class, call).is_none()
            })
            || class
                .bases
                .iter()
                .map(|base| csharp::base_type(base))
                .chain(class.channel.iter().map(String::as_str))
                .chain(class.fields.values().map(String::as_str))
                .any(changed)
            || class
                .methods
                .iter()
                .flat_map(|m| &m.calls)
                .filter_map(|c| c.local_type.as_deref())
                .any(changed)
            || class
                .commands
                .values()
                .flat_map(|commands| commands.values())
                .filter_map(|cmd| cmd.procedure.as_ref())
                .any(|(proc, _)| self.sql(&sql::command_name(proc)))
    }
}

fn short(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

#[derive(Default)]
pub(crate) struct Scan {
    pub excluded: Vec<(String, &'static str)>,
    pub search: Option<Search>,
    pub projects: project::Projects,
    pub sql_reader: sql::Reader,
}

// Damaged SQL can hide a link that no queried path would show.
pub(crate) fn unread_summary(unread: &[(String, sql::Gap)]) -> String {
    if unread.is_empty() {
        String::new()
    } else {
        format!(" | unread SQL parts {}", unread.len())
    }
}

pub(crate) fn unread_details(unread: &[(String, sql::Gap)]) -> String {
    unread
        .iter()
        .map(|(path, gap)| {
            format!(
                "\nunread\t{}\t{}\t{}",
                gap.reason,
                path.replace(['\t', '\n', '\r'], " "),
                gap.line
            )
        })
        .collect()
}

pub(crate) fn exclusion_details(excluded: &[(String, &str)]) -> String {
    excluded
        .iter()
        .map(|(path, reason)| {
            format!(
                "\nexcluded\t{reason}\t{}",
                path.replace(['\t', '\n', '\r'], " ")
            )
        })
        .collect()
}

fn collect(
    root: &Path,
    dir: &Path,
    scope: &Scope,
    files: &mut Vec<String>,
    scan: &mut Scan,
) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("Cannot list {}", dir.display()))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let kind = entry.file_type()?;
        let path = entry
            .path()
            .strip_prefix(root)?
            .to_str()
            .context("Non-UTF-8 path")?
            .replace('\\', "/");
        let reason = if scope.excludes(&path) {
            Some("exclusion list")
        } else if kind.is_symlink() {
            Some("symbolic link")
        } else if kind.is_dir() && name.starts_with('.') {
            Some("hidden directory")
        } else if kind.is_dir()
            && matches!(
                name.as_str(),
                "target" | "bin" | "obj" | "node_modules" | "packages"
            )
        {
            Some("build or dependency directory")
        } else {
            None
        };
        if let Some(reason) = reason {
            scan.excluded.push((path, reason));
        } else if kind.is_dir() {
            collect(root, &entry.path(), scope, files, scan)?;
        } else if kind.is_file()
            && [".cs", ".csproj", ".sql"]
                .iter()
                .any(|ext| name.ends_with(ext))
        {
            files.push(path);
        }
    }
    Ok(())
}

// The stored key covers the reader version, the extension and the exact content.
fn seed(path: &str, sql_reader: sql::Reader) -> Sha256 {
    let mut sum = Sha256::new();
    let extension = extension(path);
    // Changing a reader's facts invalidates only files of that type.
    match extension.as_str() {
        "cs" => sum.update(b"evidence-v8\0"),
        "csproj" => sum.update(b"project-v2\0"),
        "sql" => match sql_reader {
            sql::Reader::Legacy => sum.update(b"dynamic-v4\0"),
            sql::Reader::TreeSitter => sum.update(b"tree-sitter-2e676993-v5\0"),
        },
        _ => {}
    }
    sum.update(&extension);
    sum.update([0]);
    sum
}

fn extension(path: &str) -> String {
    path.rsplit('.').next().unwrap().to_ascii_lowercase()
}

struct ContentQueries<'db> {
    exists: rusqlite::Statement<'db>,
    insert: rusqlite::Statement<'db>,
    spans: rusqlite::Statement<'db>,
    unread: rusqlite::Statement<'db>,
    tables: rusqlite::Statement<'db>,
}

fn index_file(
    queries: &mut ContentQueries<'_>,
    root: &Path,
    source: std::io::Result<read::Source>,
    path: &str,
    old: Option<&[u8]>,
    search: Option<&mut Search>,
    sql_reader: sql::Reader,
) -> Result<Vec<u8>> {
    let cannot_read = || format!("Cannot read {path}");
    let read::Source { key, bytes } = source.with_context(cannot_read)?;
    let searching = search.is_some() && extension(path) != "csproj";
    if old == Some(key.as_slice()) && !searching {
        return Ok(key);
    }
    let (hash, bytes) = match bytes {
        Some(bytes) => (key, bytes),
        // Only the key was kept. Key what is read now, since that is parsed.
        None => read::whole(&root.join(path), seed(path, sql_reader)).with_context(cannot_read)?,
    };
    let unchanged = old == Some(hash.as_slice());
    let source = std::str::from_utf8(&bytes)
        .with_context(|| format!("Cannot read UTF-8 source {path}"))?
        .trim_start_matches('\u{feff}');
    let exists = unchanged || queries.exists.query_row([&hash], |r| r.get::<_, bool>(0))?;
    let spans = if !exists {
        let (facts, spans) = Facts::read(path, source, sql_reader)?;
        queries.insert.execute(params![
            hash,
            serde_json::to_vec(&facts)?,
            serde_json::to_vec(&spans)?
        ])?;
        if let Facts::Sql(sql) = &facts {
            if !sql.gaps.is_empty() {
                queries
                    .unread
                    .execute(params![hash, serde_json::to_vec(&sql.gaps)?])?;
            }
            // A partial refresh needs every spelling without reading every file.
            let names = sql.table_names();
            if !names.is_empty() {
                queries
                    .tables
                    .execute(params![hash, serde_json::to_vec(&names)?])?;
            }
        }
        spans
    } else if searching {
        queries.spans.query_row([&hash], |row| {
            Ok(serde_json::from_slice(row.get_ref(0)?.as_blob()?))
        })??
    } else {
        Vec::new()
    };
    if let Some(search) = search {
        search.file(path, source, &spans)?;
    }
    Ok(hash)
}

fn projects(db: &Connection) -> Result<project::Projects> {
    let mut manifests = BTreeMap::new();
    let mut query=db.prepare("SELECT f.path,c.facts FROM files f JOIN contents c ON c.hash=f.hash WHERE f.path LIKE '%.csproj'")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        if let Facts::Project(p) = serde_json::from_slice(row.get_ref(1)?.as_blob()?)? {
            manifests.insert(row.get(0)?, p);
        }
    }
    Ok(project::Projects::new(manifests))
}

fn merge_types(
    classes: &mut crate::graph::Classes,
    file: &str,
    owners: &[String],
    types: impl IntoIterator<Item = (String, csharp::Class)>,
) {
    let Some((last, others)) = owners.split_last() else {
        return;
    };
    for (name, mut class) in types {
        class.set_file(file);
        for project in others {
            classes
                .entry((project.clone(), name.clone()))
                .or_default()
                .merge(class.clone());
        }
        classes
            .entry((last.clone(), name))
            .or_default()
            .merge(class);
    }
}

pub(crate) fn refresh(
    db: &Connection,
    root: &Path,
    reset: bool,
    scope: &Scope,
    scan: &mut Scan,
) -> Result<Option<Update>> {
    let mut files = Vec::new();
    collect(root, root, scope, &mut files, scan).context("read failures 1")?;
    scan.excluded.sort();
    files.sort();
    let mut old = db
        .prepare("SELECT path, hash FROM files")?
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let mut touched = HashSet::new();
    let mut previous = BTreeMap::new();
    let mut before_projects = None;
    let mut existing_only = !reset;
    let mut failures = Vec::new();
    let mut queries = ContentQueries {
        exists: db.prepare("SELECT EXISTS(SELECT 1 FROM contents WHERE hash=?)")?,
        insert: db.prepare("INSERT INTO contents(hash,facts,spans) VALUES(?,?,?)")?,
        spans: db.prepare("SELECT spans FROM contents WHERE hash=?")?,
        unread: db.prepare("INSERT INTO sql_unread(hash,gaps) VALUES(?,?)")?,
        tables: db.prepare("INSERT INTO sql_tables(hash,names) VALUES(?,?)")?,
    };
    let mut save = db.prepare(
        "INSERT INTO files(path,hash) VALUES(?,?)
             ON CONFLICT(path) DO UPDATE SET hash=excluded.hash",
    )?;
    let searching = scan.search.is_some();
    let sql_reader = scan.sql_reader;
    // Contents are needed to search and for files not indexed before. Other
    // files are read for parsing only when their key differs.
    let plan = |path: &str| {
        let search = searching && extension(path) != "csproj";
        let known = old.get(path).filter(|_| !search).map(Vec::as_slice);
        (seed(path, sql_reader), known)
    };
    read::files(root, &files, plan, |path, source| {
        let before = old.get(path);
        let hash = match index_file(
            &mut queries,
            root,
            source,
            path,
            before.map(Vec::as_slice),
            scan.search.as_mut(),
            sql_reader,
        ) {
            Ok(hash) => hash,
            Err(error) if error.is::<rusqlite::Error>() || error.is::<serde_json::Error>() => {
                return Err(error);
            }
            Err(error) => {
                failures.push(format!("{error:#}"));
                return Ok(());
            }
        };
        if let Some(before) = before {
            if *before == hash {
                return Ok(());
            }
            if existing_only
                && before_projects.is_none()
                && path.to_ascii_lowercase().ends_with(".csproj")
            {
                before_projects = Some(projects(db)?);
            }
            previous.insert(path.to_owned(), before.clone());
            touched.insert(before.clone());
        } else {
            existing_only = false;
        }
        save.execute(params![path, hash])?;
        touched.insert(hash);
        Ok(())
    })?;
    if !failures.is_empty() {
        anyhow::bail!(
            "read failures {} | excluded {}\n{}{}",
            failures.len(),
            scan.excluded.len(),
            failures.join("\n"),
            exclusion_details(&scan.excluded)
        );
    }
    // What was indexed before and is no longer listed has been removed.
    old.retain(|path, _| files.binary_search(path).is_err());
    let mut deleted = HashSet::new();
    let mut delete = db.prepare("DELETE FROM files WHERE path=?")?;
    for (path, hash) in old {
        if existing_only
            && before_projects.is_none()
            && path.to_ascii_lowercase().ends_with(".csproj")
        {
            before_projects = Some(projects(db)?);
        }
        previous.insert(path.clone(), hash.clone());
        delete.execute([&path])?;
        deleted.insert(path);
        touched.insert(hash);
    }
    if !reset && touched.is_empty() {
        if scan.search.is_some() {
            scan.projects = projects(db)?;
        }
        return Ok(None);
    }
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS csharp_constructors (
        hash BLOB PRIMARY KEY REFERENCES contents(hash) ON DELETE CASCADE,
        names BLOB NOT NULL
    );
    CREATE TABLE IF NOT EXISTS csharp_classes (
        hash BLOB PRIMARY KEY REFERENCES contents(hash) ON DELETE CASCADE,
        links BLOB NOT NULL
    );
    CREATE TABLE IF NOT EXISTS csharp_signatures (
        hash BLOB PRIMARY KEY REFERENCES contents(hash) ON DELETE CASCADE,
        signatures BLOB NOT NULL
    );
    CREATE TABLE IF NOT EXISTS csharp_method_calls (
        hash BLOB PRIMARY KEY REFERENCES contents(hash) ON DELETE CASCADE,
        calls BLOB NOT NULL
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS csharp_names (
        hash BLOB PRIMARY KEY REFERENCES contents(hash) ON DELETE CASCADE,
        names BLOB NOT NULL
    ) WITHOUT ROWID",
    )?;
    let sql_count = previous
        .keys()
        .filter(|path| path.to_ascii_lowercase().ends_with(".sql"))
        .count();
    let partial = if !existing_only {
        None
    } else if sql_count == 0 {
        scan.projects = projects(db)?;
        managed::update(
            db,
            &previous,
            &deleted,
            before_projects.as_ref(),
            &scan.projects,
        )?
    } else if sql_count == previous.len() && previous.len() - deleted.len() < files.len() {
        delta::sql_update(db, &previous, &deleted)?
    } else {
        None
    };
    if let Some(update) = partial {
        let mut prune = db.prepare(
            "DELETE FROM contents WHERE hash=?1 AND NOT EXISTS
            (SELECT 1 FROM files WHERE hash=?1)",
        )?;
        for hash in touched {
            prune.execute([hash])?;
        }
        if scan.search.is_some() && sql_count != 0 {
            scan.projects = projects(db)?;
        }
        return Ok(Some(update));
    }
    let mut changed = Changed {
        projects: reset || sql_count < previous.len(),
        ..Changed::default()
    };
    let mut facts = BTreeMap::new();
    let mut query = db.prepare("SELECT hash, facts FROM contents")?;
    let mut rows = query.query([])?;
    let mut cache = managed::Cache::new(db)?;
    while let Some(row) = rows.next()? {
        let hash: Vec<u8> = row.get(0)?;
        let parsed: Facts = serde_json::from_slice(row.get_ref(1)?.as_blob()?)?;
        if let Facts::CSharp(types) = &parsed {
            cache.remember(&hash, types)?;
        }
        if touched.contains(&hash) {
            changed.mark(&parsed);
        }
        facts.insert(hash, parsed);
    }
    db.execute(
        "DELETE FROM contents WHERE NOT EXISTS
         (SELECT 1 FROM files WHERE files.hash=contents.hash)",
        [],
    )?;
    let paths = db
        .prepare("SELECT path,hash FROM files ORDER BY path")?
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    scan.projects = projects(db)?;
    let projects = &scan.projects;
    let mut classes = BTreeMap::<(String, String), csharp::Class>::new();
    let mut sql = Vec::new();
    for (file, hash) in &paths {
        match &facts[hash] {
            Facts::Project(_) => {}
            Facts::Sql(objects) => sql.push((file.as_str(), objects)),
            Facts::CSharp(types) => {
                merge_types(
                    &mut classes,
                    file,
                    &projects.owners(file),
                    types
                        .iter()
                        .map(|(name, class)| (name.clone(), class.clone())),
                );
            }
        }
    }
    for class in classes.values_mut() {
        class.finish_controls();
    }
    // A partial implementation can declare the contract and its methods in
    // separate files. Changes on either side invalidate the contract binding.
    for ((_, name), class) in &classes {
        if changed.classes.contains(short(name)) {
            changed
                .classes
                .extend(class.bases.iter().map(|b| csharp::base_name(b).to_owned()));
        }
    }
    // The nearest eligible method may change in any ancestor, including when
    // a base file disappears. Invalidate all descendants of a changed type.
    // A constructor that only constructs likewise depends on what it constructs,
    // which decides whether it is in the graph at all.
    let mut descendants = BTreeMap::<&str, Vec<&str>>::new();
    for ((_, name), class) in &classes {
        let built = class
            .methods
            .iter()
            .filter(|m| m.setup)
            .flat_map(|m| &m.calls)
            .map(|call| call.name.as_str());
        for used in class
            .bases
            .iter()
            .map(|b| csharp::base_name(b))
            .chain(built)
        {
            descendants.entry(used).or_default().push(short(name));
        }
    }
    let mut pending: Vec<_> = changed.classes.iter().cloned().collect();
    while let Some(parent) = pending.pop() {
        if let Some(children) = descendants.get(parent.as_str()) {
            for child in children {
                if changed.classes.insert((*child).to_owned()) {
                    pending.push((*child).to_owned());
                }
            }
        }
    }
    Ok(Some(Update::Full(Graph::build(
        &classes, &sql, projects, &changed,
    ))))
}
