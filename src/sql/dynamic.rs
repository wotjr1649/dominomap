//! Resolve only text that reaches an execution site in this procedure.
//! Fragments, including literal values, are discarded before indexing.
use std::collections::{BTreeMap, BTreeSet};

use super::{
    Execution, Kind, Token, after_permissions, common_tables, object_name, physical_accesses,
    punctuation, tokens, word,
};

// A placeholder is part of its enclosing identifier. In particular a suffix
// supplied at runtime must not leave a plausible but incomplete table name.
pub(super) const UNKNOWN: char = '\u{fffc}';

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Text {
    pub sql: String,
    lines: BTreeSet<usize>,
    // Entry i maps reconstructed line i+1 to the source fragment that began it.
    pub origins: Vec<usize>,
}

type Variables = BTreeMap<String, Text>;

impl Text {
    fn unknown(line: usize) -> Self {
        Self {
            sql: UNKNOWN.into(),
            lines: BTreeSet::from([line]),
            origins: vec![line],
        }
    }

    fn append(&mut self, piece: &Self) {
        // Adjacent unknown parts are one unknown part. Loop states then settle.
        let sql = match piece.sql.strip_prefix(UNKNOWN) {
            Some(rest) if self.sql.ends_with(UNKNOWN) => rest,
            _ => &piece.sql,
        };
        // Bound repeated self-concatenation independently of source file size.
        if self.sql.len() + sql.len() > 8 * 1024 * 1024 {
            self.sql = UNKNOWN.into();
            self.origins.truncate(1);
        } else {
            if self.sql.is_empty() || self.sql.ends_with('\n') {
                self.origins.pop();
                self.origins.extend(&piece.origins);
            } else {
                self.origins.extend(piece.origins.iter().skip(1));
            }
            self.sql.push_str(sql);
        }
        self.lines.extend(&piece.lines);
    }
}

fn variable(t: &[Token], i: usize) -> Option<String> {
    match &t.get(i)?.kind {
        Kind::Word(name) if name.starts_with('@') => Some(name.to_ascii_lowercase()),
        _ => None,
    }
}

pub(super) fn after_parens(t: &[Token], open: usize) -> usize {
    let mut depth = 0;
    for i in open..t.len() {
        if punctuation(t, i, '(') {
            depth += 1;
        } else if punctuation(t, i, ')') {
            depth -= 1;
            if depth == 0 {
                return i + 1;
            }
        }
    }
    t.len()
}

// Return the value and the first token outside this expression. Unsupported
// operands consume their own arguments, never the rest of a concatenation.
fn expression(t: &[Token], mut i: usize, env: &Variables, depth: usize) -> (Text, usize) {
    let mut out = Text::default();
    while let Some(tok) = t.get(i) {
        let line = tok.line;
        if word(t, i, "N") && matches!(t.get(i + 1).map(|x| &x.kind), Some(Kind::Literal(_))) {
            i += 1;
        }
        let mut end = i + 1;
        if let Kind::Literal(s) = &t[i].kind {
            out.append(&Text {
                sql: s.clone(),
                lines: BTreeSet::from([line]),
                origins: (line..=line + s.bytes().filter(|b| *b == b'\n').count()).collect(),
            });
        } else if let Some(name) = variable(t, i) {
            if let Some(value) = env.get(&name) {
                out.append(value);
            } else {
                out.append(&Text::unknown(line));
            }
        } else if punctuation(t, i, '(') {
            end = after_parens(t, i);
            if depth < 24 && end > i + 1 && punctuation(t, end - 1, ')') {
                let (part, stop) = expression(t, i + 1, env, depth + 1);
                if stop == end - 1 {
                    out.append(&part);
                } else {
                    out.append(&Text::unknown(line));
                }
            } else {
                out.append(&Text::unknown(line));
            }
        } else {
            if punctuation(t, i + 1, '(') {
                end = after_parens(t, i + 1);
            }
            out.append(&Text::unknown(line));
        }
        i = end;
        if !punctuation(t, i, '+') {
            break;
        }
        i += 1;
    }
    (out, i)
}

fn starts_statement(t: &[Token], i: usize) -> bool {
    match t.get(i).map(|token| &token.kind) {
        Some(Kind::Punctuation(';') | Kind::Boundary) => true,
        // OFFSET ... ROWS FETCH belongs to its SELECT.
        Some(Kind::Word(_)) if word(t, i, "FETCH") => {
            i == 0 || !(word(t, i - 1, "ROWS") || word(t, i - 1, "ROW"))
        }
        Some(Kind::Word(name)) => [
            "ALTER",
            "BEGIN",
            "BREAK",
            "CLOSE",
            "COMMIT",
            "CONTINUE",
            "CREATE",
            "DEALLOCATE",
            "DECLARE",
            "DELETE",
            "DENY",
            "DROP",
            "ELSE",
            "END",
            "EXEC",
            "EXECUTE",
            "GOTO",
            "GRANT",
            "IF",
            "INSERT",
            "MERGE",
            "OPEN",
            "PRINT",
            "RAISERROR",
            "RECEIVE",
            "RETURN",
            "REVOKE",
            "ROLLBACK",
            "SAVE",
            "SELECT",
            "SET",
            "THROW",
            "TRUNCATE",
            "UPDATE",
            "USE",
            "WAITFOR",
            "WHILE",
        ]
        .iter()
        .any(|keyword| name.eq_ignore_ascii_case(keyword)),
        _ => false,
    }
}

// Find where the next statement or one of `clauses` begins. Brackets and CASE
// expressions are passed over as units.
fn next_boundary(t: &[Token], mut i: usize, clauses: &[&str]) -> usize {
    let mut cases = 0;
    while i < t.len() {
        if punctuation(t, i, '(') {
            i = after_parens(t, i);
            continue;
        }
        if word(t, i, "CASE") {
            cases += 1;
        } else if cases > 0 {
            if word(t, i, "END") {
                cases -= 1;
            }
        } else if starts_statement(t, i) || clauses.iter().any(|clause| word(t, i, clause)) {
            break;
        }
        i += 1;
    }
    i
}

fn next_start(t: &[Token], i: usize) -> usize {
    next_boundary(t, i, &[])
}

// One entry of an assignment list ends at a comma or where the statement moves on.
fn item_end(t: &[Token], mut i: usize) -> usize {
    const CLAUSES: &[&str] = &[
        "FOR", "FROM", "GROUP", "HAVING", "INTO", "OPTION", "ORDER", "OUTPUT", "UNION", "WHEN",
        "WHERE",
    ];
    let mut cases = 0;
    while i < t.len() {
        if punctuation(t, i, '(') {
            i = after_parens(t, i);
            continue;
        }
        if word(t, i, "CASE") {
            cases += 1;
        } else if cases > 0 {
            if word(t, i, "END") {
                cases -= 1;
            }
        } else if punctuation(t, i, ',')
            || starts_statement(t, i)
            || CLAUSES.iter().any(|clause| word(t, i, clause))
        {
            break;
        }
        i += 1;
    }
    i
}

// Apply a comma-separated list that starts at `i`. Entries that do not assign a
// variable, such as columns in UPDATE SET, are passed over.
fn assign(t: &[Token], mut i: usize, declaration: bool, line: usize, env: &mut Variables) -> usize {
    loop {
        if let Some(key) = variable(t, i) {
            i += 1;
            if declaration {
                i += usize::from(word(t, i, "AS"));
                if let Some((_, end)) = object_name(t, i) {
                    i = end;
                }
                if punctuation(t, i, '(') {
                    i = after_parens(t, i);
                }
                env.remove(&key);
            }
            let append = punctuation(t, i, '+') && punctuation(t, i + 1, '=');
            // `-=`, `.modify(...)` and the like write a value that is not read here.
            let unread = match t.get(i).map(|x| &x.kind) {
                Some(Kind::Other) => punctuation(t, i + 1, '='),
                Some(Kind::Dot) => true,
                _ => false,
            };
            if append || punctuation(t, i, '=') {
                let (mut value, end) = expression(t, i + 1 + usize::from(append), env, 0);
                value.lines.insert(line);
                // An operator after the value means only part of it was read.
                if matches!(
                    t.get(end).map(|x| &x.kind),
                    Some(Kind::Other | Kind::Dot | Kind::Punctuation('='))
                ) || word(t, end, "COLLATE")
                {
                    env.insert(key, Text::unknown(line));
                } else if append {
                    env.entry(key)
                        .or_insert_with(|| Text::unknown(line))
                        .append(&value);
                } else {
                    env.insert(key, value);
                }
                // Skip the whole value, including a CASE expression.
                i += 1 + usize::from(append);
            } else if unread {
                env.insert(key, Text::unknown(line));
            }
        }
        i = item_end(t, i);
        if !punctuation(t, i, ',') {
            return i;
        }
        i += 1;
    }
}

// SELECT and RECEIVE can put a row limit before the first assigned variable.
fn first_variable(t: &[Token], start: usize) -> Option<usize> {
    let mut i = start + 1;
    i += usize::from(word(t, i, "ALL") || word(t, i, "DISTINCT"));
    if word(t, i, "TOP") {
        i = if punctuation(t, i + 1, '(') {
            after_parens(t, i + 1)
        } else {
            i + 2
        };
        i += usize::from(word(t, i, "PERCENT"));
        i += if word(t, i, "WITH") { 2 } else { 0 };
    }
    variable(t, i).map(|_| i)
}

fn execute(t: &[Token], i: usize) -> bool {
    (word(t, i, "EXEC") || word(t, i, "EXECUTE")) && !word(t, i + 1, "AS")
}

// The caller selects how to interpret each assembled batch. No parser or
// graph-specific state is kept in the variable environments.
type BatchReader<'a> = dyn FnMut(usize, &Text, Execution, &mut Vec<Execution>) + 'a;

fn run(
    t: &[Token],
    start: usize,
    env: &Variables,
    out: &mut Vec<Execution>,
    read: &mut BatchReader<'_>,
) {
    let line = t[start].line;
    let mut i = start + 1;
    if variable(t, i).is_some() && punctuation(t, i + 1, '=') {
        i += 2;
    }
    let mut site = Execution {
        line,
        target: None,
        operation: None,
        sources: Vec::new(),
        dynamic: true,
    };
    let text = if punctuation(t, i, '(') {
        let end = after_parens(t, i);
        if word(t, end, "AT") || !punctuation(t, end - 1, ')') {
            out.push(site);
            return;
        }
        let (value, stop) = expression(t, i + 1, env, 0);
        if stop != end - 1 {
            out.push(site);
            return;
        }
        value
    } else if let Some((name, end)) = object_name(t, i) {
        if !matches!(
            name.to_ascii_lowercase().as_str(),
            "sp_executesql" | "sys.sp_executesql"
        ) {
            site.target = Some(name);
            site.dynamic = false;
            out.push(site);
            return;
        }
        i = end;
        if word(t, i, "@stmt") && punctuation(t, i + 1, '=') {
            i += 2;
        }
        expression(t, i, env, 0).0
    } else {
        // EXEC @procedure names a procedure. EXEC (@batch) executes text.
        if let Some(value) = variable(t, i).and_then(|key| env.get(&key)) {
            let name = tokens(&value.sql);
            site.sources.extend(&value.lines);
            if let Some((target, end)) = object_name(&name, 0)
                && end == name.len()
                && !target.contains(UNKNOWN)
            {
                site.target = Some(target);
            }
        }
        out.push(site);
        return;
    };
    site.sources = text.lines.iter().copied().collect();
    read(t[start].offset, &text, site, out);
}

fn legacy_batch(_: usize, text: &Text, site: Execution, out: &mut Vec<Execution>) {
    let sql = tokens(&text.sql);
    let common = common_tables(&sql);
    let mut accesses = Vec::new();
    let before = out.len();
    let mut statements = 0;
    for k in 0..sql.len() {
        if k < statements {
            continue;
        }
        if let Some(end) = after_permissions(&sql, k) {
            statements = end;
            continue;
        }
        if let Some(write) = physical_accesses(&sql, k, &common, &mut accesses) {
            out.push(Execution {
                operation: Some(write.operation),
                ..site.clone()
            });
        }
        if execute(&sql, k) {
            let mut callee = site.clone();
            let mut first = k + 1;
            if variable(&sql, first).is_some() && punctuation(&sql, first + 1, '=') {
                first += 2;
            }
            if let Some((name, _)) = object_name(&sql, first)
                && !name.contains(UNKNOWN)
                && !name
                    .rsplit('.')
                    .next()
                    .unwrap()
                    .eq_ignore_ascii_case("sp_executesql")
            {
                callee.target = Some(name);
            }
            out.push(callee);
        }
    }
    if accesses.is_empty() && out.len() == before {
        out.push(site);
        return;
    }
    for access in accesses {
        let known = !access.table.contains(UNKNOWN);
        out.push(Execution {
            target: known.then_some(access.table),
            operation: Some(access.operation),
            ..site.clone()
        });
    }
}

// BEGIN TRANSACTION and its relatives open no block.
fn block_begin(t: &[Token], i: usize) -> bool {
    word(t, i, "BEGIN")
        && ![
            "TRAN",
            "TRANSACTION",
            "DISTRIBUTED",
            "DIALOG",
            "CONVERSATION",
        ]
        .iter()
        .any(|next| word(t, i + 1, next))
}

fn block_end(t: &[Token], start: usize) -> usize {
    let mut open = 1;
    for i in start + 1..t.len() {
        if block_begin(t, i) || word(t, i, "CASE") {
            open += 1;
        } else if word(t, i, "END") && !word(t, i + 1, "CONVERSATION") {
            open -= 1;
            if open == 0 {
                // TRY and CATCH form one statement.
                if word(t, i + 1, "TRY") && block_begin(t, i + 2) {
                    return block_end(t, i + 2);
                }
                return i + 1 + usize::from(word(t, i + 1, "CATCH"));
            }
        }
    }
    t.len()
}

// DROP ... IF EXISTS is a clause. An IF statement tests a bracketed query.
fn if_statement(t: &[Token], i: usize) -> bool {
    word(t, i, "IF") && !(word(t, i + 1, "EXISTS") && !punctuation(t, i + 2, '('))
}

pub(super) fn statement_end(t: &[Token], start: usize, depth: usize) -> usize {
    if start >= t.len() || depth > 24 {
        return t.len();
    }
    if block_begin(t, start) {
        return block_end(t, start);
    }
    if word(t, start, "IF") {
        return branches(t, start, depth + 1).2;
    }
    if word(t, start, "WHILE") || word(t, start, "WITH") {
        return statement_end(t, next_start(t, start + 1), depth + 1);
    }
    if word(t, start, "MERGE") {
        let mut i = start + 1;
        while i < t.len() && !punctuation(t, i, ';') {
            i = if punctuation(t, i, '(') {
                after_parens(t, i)
            } else {
                i + 1
            };
        }
        return i;
    }
    // Some statements contain words that could also begin the next one.
    let mut own_set = word(t, start, "UPDATE") || word(t, start, "ALTER");
    let mut own_source = word(t, start, "INSERT");
    let mut i = next_start(t, start + 1);
    while i < t.len() {
        let after = |previous| word(t, i - 1, previous);
        if word(t, i, "SELECT")
            && ["UNION", "ALL", "EXCEPT", "INTERSECT"]
                .into_iter()
                .any(after)
            || (word(t, i, "SELECT") || word(t, i, "UPDATE")) && after("FOR")
        {
        } else if own_set && word(t, i, "SET") {
            own_set = false;
        } else if own_source
            && (word(t, i, "SELECT")
                || word(t, i, "EXEC")
                || word(t, i, "EXECUTE")
                || matches!(t[i].kind, Kind::Boundary))
            && !(start..i).any(|k| word(t, k, "VALUES") || word(t, k, "DEFAULT"))
        {
            own_source = false;
        } else {
            break;
        }
        i = next_start(t, i + 1);
    }
    i
}

fn branches(t: &[Token], start: usize, depth: usize) -> (usize, usize, usize) {
    let then = next_start(t, start + 1);
    let end = statement_end(t, then, depth);
    let otherwise = end + usize::from(punctuation(t, end, ';'));
    if word(t, otherwise, "ELSE") {
        (then, otherwise, statement_end(t, otherwise + 1, depth))
    } else {
        (then, otherwise, otherwise)
    }
}

// Merge whole environments, never individual choices from unrelated arms.
fn merge(paths: &mut Vec<Variables>, other: Vec<Variables>) {
    for path in other {
        if !paths.contains(&path) {
            paths.push(path)
        }
    }
    if paths.len() > 32 {
        let mut common = paths.pop().unwrap();
        common.retain(|key, value| paths.iter().all(|p| p.get(key) == Some(value)));
        paths.clear();
        paths.push(common);
    }
}

// Variables that the statements in `t` can write.
fn written(t: &[Token]) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut fetched = false;
    for i in 0..t.len() {
        fetched =
            word(t, i, "INTO") || fetched && (variable(t, i).is_some() || punctuation(t, i, ','));
        let assigned = punctuation(t, i + 1, '=')
            || punctuation(t, i + 2, '=')
            || word(t, i + 1, "OUTPUT")
            || word(t, i + 1, "OUT");
        if (fetched || assigned)
            && let Some(name) = variable(t, i)
        {
            names.insert(name);
        }
    }
    names
}

struct Walk<'a, 'r> {
    result: Vec<Execution>,
    read: &'a mut BatchReader<'r>,
    // States that left the innermost loop through BREAK or CONTINUE.
    exits: Vec<Variables>,
    loops: usize,
}

impl Walk<'_, '_> {
    // One run through a loop body, from the states that can enter it.
    fn pass(&mut self, body: &[Token], entry: &[Variables], depth: usize) -> Vec<Variables> {
        let mut out = entry.to_vec();
        let outer = std::mem::take(&mut self.exits);
        self.loops += 1;
        self.scan(body, &mut out, depth + 1);
        self.loops -= 1;
        let exits = std::mem::replace(&mut self.exits, outer);
        merge(&mut out, exits);
        out
    }

    fn repeat(&mut self, body: &[Token], paths: &mut Vec<Variables>, depth: usize) {
        let first = self.result.len();
        // The body may not run at all.
        let mut entry = paths.clone();
        let mut stable = false;
        // Bound the repeated work of nested loops.
        if self.loops < 3 {
            for _ in 0..2 {
                let out = self.pass(body, &entry, depth);
                stable = out.iter().all(|path| entry.contains(path));
                if stable {
                    break;
                }
                merge(&mut entry, out);
            }
        }
        if !stable {
            // Later rounds can build other values, so also try what the body
            // writes as unknown.
            let names = written(body);
            let mut unknown = entry.clone();
            for path in &mut unknown {
                path.retain(|name, _| !names.contains(name));
            }
            merge(&mut entry, unknown);
            let out = self.pass(body, &entry, depth);
            merge(&mut entry, out);
        }
        *paths = entry;
        let mut index = first;
        while index < self.result.len() {
            if self.result[first..index].contains(&self.result[index]) {
                self.result.remove(index);
            } else {
                index += 1;
            }
        }
    }

    fn scan(&mut self, t: &[Token], paths: &mut Vec<Variables>, depth: usize) {
        let mut i = 0;
        while i < t.len() {
            let line = t[i].line;
            if if_statement(t, i) && depth < 24 {
                let (then, otherwise, end) = branches(t, i, depth);
                let mut other = paths.clone();
                self.scan(&t[then..otherwise], paths, depth + 1);
                if otherwise < end {
                    self.scan(&t[otherwise + 1..end], &mut other, depth + 1);
                }
                merge(paths, other);
                i = end;
                continue;
            }
            if word(t, i, "WHILE") && depth < 24 {
                let body = next_start(t, i + 1);
                let end = statement_end(t, body, depth);
                self.repeat(&t[body..end], paths, depth);
                i = end;
                continue;
            }
            if word(t, i, "BREAK") || word(t, i, "CONTINUE") {
                merge(&mut self.exits, paths.clone());
            }
            if (word(t, i, "DECLARE") || word(t, i, "SET")) && variable(t, i + 1).is_some() {
                let declaration = word(t, i, "DECLARE");
                let mut end = i + 1;
                for env in paths.iter_mut() {
                    end = assign(t, i + 1, declaration, line, env);
                }
                i = end;
                continue;
            }
            if (word(t, i, "SELECT") || word(t, i, "RECEIVE"))
                && let Some(first) = first_variable(t, i)
            {
                // An assignment with no matching rows retains its old value.
                let before = paths.clone();
                let mut end = first;
                for env in paths.iter_mut() {
                    end = assign(t, first, false, line, env);
                }
                if word(t, i, "RECEIVE") || word(t, end, "FROM") || word(t, end, "WHERE") {
                    merge(paths, before);
                }
                i = end;
                continue;
            }
            if word(t, i, "UPDATE") && !(i > 0 && word(t, i - 1, "FOR")) {
                let set = next_start(t, i + 1);
                if word(t, set, "SET") {
                    let before = paths.clone();
                    let mut end = set + 1;
                    for env in paths.iter_mut() {
                        end = assign(t, set + 1, false, line, env);
                    }
                    merge(paths, before);
                    i = end;
                    continue;
                }
            }
            if word(t, i, "FETCH") && starts_statement(t, i) {
                let mut into = next_boundary(t, i + 1, &["INTO"]);
                if word(t, into, "INTO") {
                    // A failed fetch leaves the variables as they were.
                    let before = paths.clone();
                    into += 1;
                    while let Some(name) = variable(t, into) {
                        for env in paths.iter_mut() {
                            env.insert(name.clone(), Text::unknown(line));
                        }
                        into += 1 + usize::from(punctuation(t, into + 1, ','));
                    }
                    merge(paths, before);
                    i = into;
                    continue;
                }
            }
            let executes = execute(t, i);
            if executes {
                let first = self.result.len();
                for env in paths.iter() {
                    let mut references = Vec::new();
                    run(t, i, env, &mut references, self.read);
                    for reference in references {
                        if !self.result[first..].contains(&reference) {
                            self.result.push(reference)
                        }
                    }
                }
            }
            // A return status overwrites its variable, whoever runs the call.
            let status =
                (executes || matches!(t[i].kind, Kind::Boundary)) && punctuation(t, i + 2, '=');
            let written = if status {
                variable(t, i + 1)
            } else if !executes && (word(t, i + 1, "OUTPUT") || word(t, i + 1, "OUT")) {
                // A callee can overwrite a caller's batch variable.
                variable(t, i)
            } else {
                None
            };
            if let Some(name) = written {
                for env in paths.iter_mut() {
                    env.remove(&name);
                }
            }
            i += 1;
        }
    }
}

pub(super) fn extract(t: &[Token]) -> Vec<Execution> {
    extract_with(t, &mut legacy_batch)
}

pub(super) fn extract_with(t: &[Token], read: &mut BatchReader<'_>) -> Vec<Execution> {
    let mut walk = Walk {
        result: Vec::new(),
        read,
        exits: Vec::new(),
        loops: 0,
    };
    if (0..t.len()).any(|i| execute(t, i)) {
        walk.scan(t, &mut vec![Variables::new()], 0);
    }
    walk.result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::{Operation, extract as read_sql};

    fn references(text: &str) -> Vec<(Option<String>, Option<Operation>)> {
        extract(&tokens(text))
            .into_iter()
            .map(|e| (e.target, e.operation))
            .collect()
    }

    #[test]
    fn recovers_literal_and_variable_writes_in_order_without_reading_decoys() {
        use Operation::*;
        let sql = r#"
            DECLARE @schema sysname=N'[sales]', @sql nvarchar(max);
            SET @sql=N'UPDATE sales.Discarded SET flag = 1';
            SELECT @sql=N'INSERT INTO ' + (@schema + N'.[Stock]') + N' SELECT * FROM sales.Incoming';
            EXECUTE (@sql);
            SET @sql=N'UPDATE s SET flag=1 FROM sales.Stock AS s JOIN sales.Items i ON i.id=s.id';
            EXEC sp_executesql @sql, N'@note nvarchar(max)', @note=N'SELECT * FROM sales.Decoy';
            EXEC(N'DELETE FROM sales.Stock WHERE note = ''FROM sales.Ignored''');
            -- EXEC(N'DELETE FROM sales.Comment');
            SET @sql=N'SELECT * FROM sales.Late';"#;
        assert_eq!(
            references(sql),
            vec![
                (Some("sales.Stock".into()), Some(Insert)),
                (Some("sales.Incoming".into()), Some(Select)),
                (Some("sales.Stock".into()), Some(Update)),
                (Some("sales.Items".into()), Some(Select)),
                (Some("sales.Stock".into()), Some(Delete))
            ]
        );
    }

    #[test]
    fn never_accepts_a_prefix_or_suffix_as_a_complete_object() {
        use Operation::Select;
        let sql = r#"
            EXEC (N'SELECT * FROM dbo.Fixed f JOIN dbo.Part' + @tail + N' p ON f.id=p.id');
            EXEC (N'SELECT * FROM ' + @schema + N'.Stock');
            EXEC (N'SELECT * FROM dbo.[' + @name + N']');
            EXEC (N'SELECT * FROM dbo.Fixed WHERE id=' + @id);
            EXEC (@unknown);"#;
        assert_eq!(
            references(sql),
            vec![
                (Some("dbo.Fixed".into()), Some(Select)),
                (None, Some(Select)),
                (None, Some(Select)),
                (None, Some(Select)),
                (Some("dbo.Fixed".into()), Some(Select)),
                (None, None)
            ]
        );
    }

    #[test]
    fn detects_unknown_name_boundaries_and_mixed_comma_sources() {
        let refs = references(
            r#"
            EXEC(N'SELECT * FROM [dbo].[Stock]' + @suffix);
            EXEC(N'SELECT x.id, y.id FROM dbo.Stock x, ' + @other + N' y ORDER BY x.id, y.id');
        "#,
        );
        assert_eq!(
            refs,
            vec![
                (None, Some(Operation::Select)),
                (Some("dbo.Stock".into()), Some(Operation::Select)),
                (None, Some(Operation::Select)),
            ]
        );
    }

    #[test]
    fn variable_assignments_depend_on_rows_and_output_values() {
        let refs = references(
            r#"
            DECLARE @s nvarchar(max)=N'SELECT * FROM dbo.Previous';
            SELECT @s = N'SELECT * FROM dbo.New' FROM dbo.Input WHERE id=@id;
            EXEC (@s);
            EXEC dbo.MakeText @value = @s OUTPUT;
            EXEC (@s);
        "#,
        );
        assert_eq!(refs.len(), 4, "{refs:?}");
        assert!(refs[..2].contains(&(Some("dbo.Previous".into()), Some(Operation::Select))));
        assert!(refs[..2].contains(&(Some("dbo.New".into()), Some(Operation::Select))));
        assert_eq!(refs[2], (Some("dbo.MakeText".into()), None));
        assert_eq!(refs[3], (None, None));
    }

    #[test]
    fn correlated_assignments_do_not_mix_branches() {
        use Operation::Select;
        let sql = r#"
            DECLARE @prefix nvarchar(100), @suffix nvarchar(100);
            IF @now = 1 BEGIN
                SET @prefix = N'dbo.Live'; SET @suffix = N'Orders';
            END ELSE BEGIN
                SET @prefix = N'dbo.Past'; SET @suffix = N'Lines';
            END
            EXEC(N'SELECT * FROM ' + @prefix + @suffix);
            IF @choose=1 SET @stmt=N'SELECT * FROM dbo.East'
            ELSE SET @stmt=N'SELECT * FROM dbo.West';
            EXEC sys.sp_executesql @stmt;"#;
        let mut got = references(sql);
        got.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            got,
            ["dbo.East", "dbo.LiveOrders", "dbo.PastLines", "dbo.West"]
                .map(|n| (Some(n.into()), Some(Select)))
        );
    }

    #[test]
    fn values_stay_local_and_only_dependencies_are_serialized() {
        let sql = r#"CREATE PROC dbo.First AS
            DECLARE @s nvarchar(max) = N'SELECT * FROM dbo.Items WHERE value=''invented_only''';
            EXEC(@s);
            GO
            CREATE PROC dbo.Second AS EXEC(@s);"#;
        let facts = read_sql(sql);
        assert_eq!(
            facts.procedures[0].executions[0].target.as_deref(),
            Some("dbo.Items")
        );
        assert!(facts.procedures[1].executions[0].target.is_none());
        assert!(
            !serde_json::to_string(&facts)
                .unwrap()
                .contains("invented_only")
        );
    }
}
