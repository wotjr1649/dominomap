//! Resolve only text that reaches an execution site in this procedure.
//! Fragments, including literal values, are discarded before indexing.
use std::collections::{BTreeMap, BTreeSet};

use super::{Execution, Kind, Token, object_name, punctuation, table_accesses, tokens, word};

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
        // Bound repeated self-concatenation independently of source file size.
        if self.sql.len() + piece.sql.len() > 8 * 1024 * 1024 {
            self.sql = UNKNOWN.into();
            self.origins.truncate(1);
        } else {
            if self.sql.is_empty() || self.sql.ends_with('\n') {
                self.origins.pop();
                self.origins.extend(&piece.origins);
            } else {
                self.origins.extend(piece.origins.iter().skip(1));
            }
            self.sql.push_str(&piece.sql);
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

fn after_parens(t: &[Token], open: usize) -> usize {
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

fn assign(t: &[Token], start: usize, env: &mut Variables) -> usize {
    let declaration = word(t, start, "DECLARE");
    let mut i = start + 1;
    while let Some(key) = variable(t, i) {
        i += 1;
        if declaration {
            if let Some((_, end)) = object_name(t, i) {
                i = end;
            }
            if punctuation(t, i, '(') {
                i = after_parens(t, i);
            }
            env.remove(&key);
        }
        let append = punctuation(t, i, '+') && punctuation(t, i + 1, '=');
        if append || punctuation(t, i, '=') {
            let (mut value, end) = expression(t, i + 1 + usize::from(append), env, 0);
            value.lines.insert(t[start].line);
            if append {
                env.entry(key)
                    .or_insert_with(|| Text::unknown(t[start].line))
                    .append(&value);
            } else {
                env.insert(key, value);
            }
            i = end;
        }
        if !punctuation(t, i, ',') {
            break;
        }
        i += 1;
    }
    i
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
    let mut accesses = Vec::new();
    let before = out.len();
    for k in 0..sql.len() {
        table_accesses(&sql, k, &mut accesses);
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

fn statement_start(t: &[Token], mut i: usize) -> usize {
    while i < t.len() {
        if punctuation(t, i, '(') {
            i = after_parens(t, i);
        } else if punctuation(t, i, ';')
            || [
                "BEGIN",
                "SET",
                "DECLARE",
                "SELECT",
                "EXEC",
                "EXECUTE",
                "IF",
                "PRINT",
                "RETURN",
                "INSERT",
                "UPDATE",
                "DELETE",
                "RAISERROR",
                "END",
                "ELSE",
            ]
            .iter()
            .any(|keyword| word(t, i, keyword))
        {
            break;
        } else {
            i += 1;
        }
    }
    i
}

fn statement_end(t: &[Token], start: usize, depth: usize) -> usize {
    if start >= t.len() || depth > 24 {
        return t.len();
    }
    if word(t, start, "BEGIN") {
        let mut open = 1;
        for i in start + 1..t.len() {
            if word(t, i, "BEGIN") || word(t, i, "CASE") {
                open += 1
            }
            if word(t, i, "END") {
                open -= 1;
                if open == 0 {
                    return i + 1;
                }
            }
        }
        return t.len();
    }
    if word(t, start, "IF") {
        return branches(t, start, depth + 1).2;
    }
    if (word(t, start, "SET") || word(t, start, "DECLARE") || word(t, start, "SELECT"))
        && variable(t, start + 1).is_some()
    {
        return assign(t, start, &mut Variables::new());
    }
    statement_start(t, start + 1)
}

fn branches(t: &[Token], start: usize, depth: usize) -> (usize, usize, usize) {
    let then = statement_start(t, start + 1);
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

fn scan(
    t: &[Token],
    paths: &mut Vec<Variables>,
    depth: usize,
    result: &mut Vec<Execution>,
    read: &mut BatchReader<'_>,
) {
    let mut i = 0;
    while i < t.len() {
        if word(t, i, "IF") && depth < 24 {
            let (then, otherwise, end) = branches(t, i, depth);
            let mut other = paths.clone();
            scan(&t[then..otherwise], paths, depth + 1, result, read);
            if otherwise < end {
                scan(&t[otherwise + 1..end], &mut other, depth + 1, result, read);
            }
            merge(paths, other);
            i = end;
            continue;
        }
        if (word(t, i, "DECLARE") || word(t, i, "SET") || word(t, i, "SELECT"))
            && variable(t, i + 1).is_some()
        {
            // A SELECT assignment with no matching rows retains its old value.
            let before = word(t, i, "SELECT").then(|| paths.clone());
            let mut end = i + 1;
            for env in paths.iter_mut() {
                end = assign(t, i, env);
            }
            if let Some(before) = before
                && (word(t, end, "FROM") || word(t, end, "WHERE"))
            {
                merge(paths, before);
            }
            i = end;
            continue;
        }
        if execute(t, i) {
            let first = result.len();
            for env in paths.iter() {
                let mut references = Vec::new();
                run(t, i, env, &mut references, read);
                for reference in references {
                    if !result[first..].contains(&reference) {
                        result.push(reference)
                    }
                }
            }
            if punctuation(t, i + 2, '=')
                && let Some(name) = variable(t, i + 1)
            {
                for env in paths.iter_mut() {
                    env.remove(&name);
                }
            }
        } else if (word(t, i + 1, "OUTPUT") || word(t, i + 1, "OUT"))
            && let Some(name) = variable(t, i)
        {
            // A callee can overwrite a caller's batch variable.
            for env in paths.iter_mut() {
                env.remove(&name);
            }
        }
        i += 1;
    }
}

pub(super) fn extract(t: &[Token]) -> Vec<Execution> {
    extract_with(t, &mut legacy_batch)
}

pub(super) fn extract_with(t: &[Token], read: &mut BatchReader<'_>) -> Vec<Execution> {
    let mut result = Vec::new();
    if (0..t.len()).any(|i| execute(t, i)) {
        scan(t, &mut vec![Variables::new()], 0, &mut result, read);
    }
    result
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
