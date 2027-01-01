mod ast;
mod dynamic;
#[cfg(test)]
mod evaluation;
mod relations;
pub(crate) mod tables;

use std::{collections::BTreeSet, ops::Range};

use crate::search::{Kind as SearchKind, Span};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Reader {
    Legacy,
    #[default]
    TreeSitter,
}

impl Reader {
    pub fn extract(self, source: &str) -> anyhow::Result<(SqlFacts, Vec<Span>)> {
        match self {
            Self::Legacy => Ok(extract_with_spans(source)),
            Self::TreeSitter => ast::extract(source),
        }
    }
}

// Quote an embedded separator so [dbo.Stock] never aliases dbo.Stock.
fn part(value: &str) -> String {
    if value.contains('.') {
        format!("[{}]", value.replace(']', "]]"))
    } else {
        value.to_owned()
    }
}

pub(crate) fn short_name(name: &str) -> &str {
    if !name.contains('[') {
        return name.rsplit('.').next().unwrap_or(name);
    }
    let mut start = 0;
    let mut quoted = false;
    let mut it = name.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        match c {
            '[' if !quoted => quoted = true,
            ']' if quoted => quoted = it.next_if(|(_, next)| *next == ']').is_some(),
            '.' if !quoted => start = i + 1,
            _ => {}
        }
    }
    &name[start..]
}

pub(crate) fn command_name(name: &str) -> String {
    if !name.contains(['[', '"']) {
        return name.to_owned();
    }
    let mut result = String::new();
    for token in tokens(name) {
        match token.kind {
            Kind::QuotedName(s) => result.push_str(&part(&s)),
            Kind::Word(s) => result.push_str(&s),
            Kind::Dot => result.push('.'),
            _ => return name.to_owned(),
        }
    }
    result
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct SqlFacts {
    pub tables: Vec<(String, usize)>,
    // Only the names. What a view reads is not analyzed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub views: Vec<(String, usize)>,
    pub procedures: Vec<Procedure>,
    // Parts of the file that could not be read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<Gap>,
}

impl SqlFacts {
    // The spellings that can stand for a table of this database, once each,
    // from fixed and from recovered text.
    pub fn table_names(&self) -> BTreeSet<&str> {
        self.procedures
            .iter()
            .flat_map(|proc| {
                proc.accesses.iter().map(|a| a.table.as_str()).chain(
                    proc.executions
                        .iter()
                        .filter(|e| e.operation.is_some())
                        .filter_map(|e| e.target.as_deref()),
                )
            })
            .filter(|name| tables::scope(name) == tables::Scope::Local)
            .collect()
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Procedure {
    pub name: String,
    pub line: usize,
    pub accesses: Vec<Access>,
    #[serde(default)]
    pub executions: Vec<Execution>,
    #[serde(default)]
    pub gaps: Vec<Gap>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct Gap {
    pub line: usize,
    pub reason: String,
}

// Keep only the dependency and the evidence needed to find it again.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Execution {
    pub line: usize,
    pub target: Option<String>,
    pub operation: Option<Operation>,
    pub sources: Vec<usize>,
    pub dynamic: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct Access {
    pub table: String,
    pub line: usize,
    pub operation: Operation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Operation {
    Select,
    Insert,
    Update,
    Delete,
}

enum Kind {
    Word(String),
    QuotedName(String),
    // Only the transient token stream holds literal values.
    Literal(String),
    Dot,
    Punctuation(char),
    // An execution that the syntax reader has already resolved or rejected.
    Boundary,
    Other,
}

struct Token {
    kind: Kind,
    line: usize,
    offset: usize,
}

fn tokens(source: &str) -> Vec<Token> {
    tokenize(source, None)
}

fn tokenize(source: &str, mut comments: Option<&mut Vec<Span>>) -> Vec<Token> {
    let mut input = source.char_indices().peekable();
    let mut line = 1;
    let mut output = Vec::new();

    while let Some((offset, ch)) = input.next() {
        let start = line;
        let mut record_comment = |end: usize| {
            if let Some(spans) = comments.as_deref_mut() {
                spans.push(Span::new(SearchKind::Comment, offset, end, start));
            }
        };
        let kind = match ch {
            '\n' => {
                line += 1;
                continue;
            }
            ch if ch.is_whitespace() || ch == '\u{feff}' => continue,
            '-' if input.next_if(|(_, ch)| *ch == '-').is_some() => {
                while input
                    .next_if(|(_, ch)| *ch != '\n' && *ch != '\r')
                    .is_some()
                {}
                record_comment(input.peek().map_or(source.len(), |(end, _)| *end));
                continue;
            }
            '/' if input.next_if(|(_, ch)| *ch == '*').is_some() => {
                let mut depth = 1;
                while let Some((_, ch)) = input.next() {
                    match ch {
                        '\n' => line += 1,
                        '/' if input.next_if(|(_, ch)| *ch == '*').is_some() => depth += 1,
                        '*' if input.next_if(|(_, ch)| *ch == '/').is_some() => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                record_comment(input.peek().map_or(source.len(), |(end, _)| *end));
                continue;
            }
            '\'' | '"' | '[' => {
                let close = if ch == '[' { ']' } else { ch };
                let mut value = String::new();
                let mut closed = false;
                while let Some((_, next)) = input.next() {
                    if next == close {
                        if input.next_if(|(_, ch)| *ch == close).is_none() {
                            closed = true;
                            break;
                        }
                    } else if next == '\n' {
                        line += 1;
                    }
                    value.push(next);
                }
                if !closed {
                    Kind::Other
                } else if ch == '\'' {
                    Kind::Literal(value)
                } else {
                    // A runtime suffix after a closed identifier can still
                    // supply another name component, e.g. [db].[schema] + @tail.
                    if input.peek().is_some_and(|(_, ch)| *ch == dynamic::UNKNOWN) {
                        value.push(dynamic::UNKNOWN);
                    }
                    Kind::QuotedName(value)
                }
            }
            '.' => Kind::Dot,
            '(' | ')' | ';' | '+' | '=' | ',' => Kind::Punctuation(ch),
            ch if name_start(ch) || ch.is_ascii_digit() => {
                let mut word = String::from(ch);
                while let Some((_, ch)) = input.next_if(|(_, ch)| name_part(*ch)) {
                    word.push(ch);
                }
                Kind::Word(word)
            }
            _ => Kind::Other,
        };
        output.push(Token {
            kind,
            line: start,
            offset,
        });
    }

    output
}

fn name_start(ch: char) -> bool {
    ch.is_alphabetic() || matches!(ch, '_' | '@' | '#' | dynamic::UNKNOWN)
}

fn name_part(ch: char) -> bool {
    name_start(ch) || ch.is_numeric() || ch == '$'
}

fn word(tokens: &[Token], index: usize, expected: &str) -> bool {
    matches!(tokens.get(index), Some(Token { kind: Kind::Word(value), .. }) if value.eq_ignore_ascii_case(expected))
}

fn name_part_at(tokens: &[Token], index: usize) -> Option<&str> {
    match &tokens.get(index)?.kind {
        Kind::Word(value)
            if value.starts_with(|ch: char| name_start(ch) && ch != '@' && ch != '#') =>
        {
            Some(value)
        }
        Kind::QuotedName(value) if !value.is_empty() && !value.contains('.') => Some(value),
        _ => None,
    }
}

fn object_name(tokens: &[Token], start: usize) -> Option<(String, usize)> {
    let mut name = name_part_at(tokens, start)?.to_owned();
    let mut end = start + 1;
    while matches!(tokens.get(end).map(|token| &token.kind), Some(Kind::Dot)) {
        name.push('.');
        name.push_str(name_part_at(tokens, end + 1)?);
        end += 2;
    }
    Some((name, end))
}

// Transact-SQL reserved words, as Microsoft Learn lists them. One of them names
// a table only when it is bracketed or quoted.
const RESERVED: &[&str] = &[
    "ADD",
    "ALL",
    "ALTER",
    "AND",
    "ANY",
    "AS",
    "ASC",
    "AUTHORIZATION",
    "BACKUP",
    "BEGIN",
    "BETWEEN",
    "BREAK",
    "BROWSE",
    "BULK",
    "BY",
    "CASCADE",
    "CASE",
    "CHECK",
    "CHECKPOINT",
    "CLOSE",
    "CLUSTERED",
    "COALESCE",
    "COLLATE",
    "COLUMN",
    "COMMIT",
    "COMPUTE",
    "CONSTRAINT",
    "CONTAINS",
    "CONTAINSTABLE",
    "CONTINUE",
    "CONVERT",
    "CREATE",
    "CROSS",
    "CURRENT",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "CURRENT_USER",
    "CURSOR",
    "DATABASE",
    "DBCC",
    "DEALLOCATE",
    "DECLARE",
    "DEFAULT",
    "DELETE",
    "DENY",
    "DESC",
    "DISK",
    "DISTINCT",
    "DISTRIBUTED",
    "DOUBLE",
    "DROP",
    "DUMP",
    "ELSE",
    "END",
    "ERRLVL",
    "ESCAPE",
    "EXCEPT",
    "EXEC",
    "EXECUTE",
    "EXISTS",
    "EXIT",
    "EXTERNAL",
    "FETCH",
    "FILE",
    "FILLFACTOR",
    "FOR",
    "FOREIGN",
    "FREETEXT",
    "FREETEXTTABLE",
    "FROM",
    "FULL",
    "FUNCTION",
    "GOTO",
    "GRANT",
    "GROUP",
    "HAVING",
    "HOLDLOCK",
    "IDENTITY",
    "IDENTITYCOL",
    "IDENTITY_INSERT",
    "IF",
    "IN",
    "INDEX",
    "INNER",
    "INSERT",
    "INTERSECT",
    "INTO",
    "IS",
    "JOIN",
    "KEY",
    "KILL",
    "LEFT",
    "LIKE",
    "LINENO",
    "LOAD",
    "MERGE",
    "NATIONAL",
    "NOCHECK",
    "NONCLUSTERED",
    "NOT",
    "NULL",
    "NULLIF",
    "OF",
    "OFF",
    "OFFSETS",
    "ON",
    "OPEN",
    "OPENDATASOURCE",
    "OPENQUERY",
    "OPENROWSET",
    "OPENXML",
    "OPTION",
    "OR",
    "ORDER",
    "OUTER",
    "OVER",
    "PERCENT",
    "PIVOT",
    "PLAN",
    "PRECISION",
    "PRIMARY",
    "PRINT",
    "PROC",
    "PROCEDURE",
    "PUBLIC",
    "RAISERROR",
    "READ",
    "READTEXT",
    "RECONFIGURE",
    "REFERENCES",
    "REPLICATION",
    "RESTORE",
    "RESTRICT",
    "RETURN",
    "REVERT",
    "REVOKE",
    "RIGHT",
    "ROLLBACK",
    "ROWCOUNT",
    "ROWGUIDCOL",
    "RULE",
    "SAVE",
    "SCHEMA",
    "SECURITYAUDIT",
    "SELECT",
    "SEMANTICKEYPHRASETABLE",
    "SEMANTICSIMILARITYDETAILSTABLE",
    "SEMANTICSIMILARITYTABLE",
    "SESSION_USER",
    "SET",
    "SETUSER",
    "SHUTDOWN",
    "SOME",
    "STATISTICS",
    "SYSTEM_USER",
    "TABLE",
    "TABLESAMPLE",
    "TEXTSIZE",
    "THEN",
    "TO",
    "TOP",
    "TRAN",
    "TRANSACTION",
    "TRIGGER",
    "TRUNCATE",
    "TRY_CONVERT",
    "TSEQUAL",
    "UNION",
    "UNIQUE",
    "UNPIVOT",
    "UPDATE",
    "UPDATETEXT",
    "USE",
    "USER",
    "VALUES",
    "VARYING",
    "VIEW",
    "WAITFOR",
    "WHEN",
    "WHERE",
    "WHILE",
    "WITH",
    "WRITETEXT",
];

// This reader takes what follows FROM or a write verb, so a reserved word there
// means the text goes on without a table name.
fn table_name(tokens: &[Token], start: usize) -> Option<(String, usize)> {
    if RESERVED
        .iter()
        .any(|reserved| word(tokens, start, reserved))
    {
        return None;
    }
    object_name(tokens, start)
}

// GRANT, DENY and REVOKE list permissions, not statements. Returns where the
// list ends. WITH GRANT OPTION starts none.
fn after_permissions(tokens: &[Token], start: usize) -> Option<usize> {
    if !["GRANT", "DENY", "REVOKE"]
        .iter()
        .any(|keyword| word(tokens, start, keyword))
        || word(tokens, start + 1, "OPTION")
    {
        return None;
    }
    (start + 1..tokens.len()).find(|&end| {
        word(tokens, end, "TO")
            || word(tokens, end, "FROM")
            || punctuation(tokens, end, ';')
            || batch_separator(tokens, end)
    })
}

fn batch_separator(tokens: &[Token], index: usize) -> bool {
    let line = tokens[index].line;
    if !word(tokens, index, "GO") || (index > 0 && tokens[index - 1].line == line) {
        return false;
    }
    match tokens.get(index + 1) {
        Some(count) if count.line == line => {
            matches!(&count.kind, Kind::Word(value) if value.bytes().all(|byte| byte.is_ascii_digit()))
                && tokens.get(index + 2).is_none_or(|next| next.line != line)
        }
        _ => true,
    }
}

fn punctuation(tokens: &[Token], index: usize, ch: char) -> bool {
    matches!(tokens.get(index).map(|token| &token.kind), Some(Kind::Punctuation(value)) if *value == ch)
}

struct Source {
    table: String,
    alias: Option<String>,
    line: usize,
}

fn table_sources(tokens: &[Token], start: usize) -> Vec<Source> {
    let mut sources = Vec::new();
    let mut depth = 0;
    let mut cases = 0;
    let mut in_from = false;
    for (index, token) in tokens.iter().enumerate().skip(start) {
        if punctuation(tokens, index, '(') {
            depth += 1;
        } else if punctuation(tokens, index, ')') {
            if depth == 0 {
                break;
            }
            depth -= 1;
        } else if depth == 0 {
            if word(tokens, index, "CASE") {
                cases += 1;
            } else if cases > 0 && word(tokens, index, "END") {
                cases -= 1;
                continue;
            }
            if punctuation(tokens, index, ';')
                || batch_separator(tokens, index)
                // Receive is not reserved, so a column or a table can be named that.
                || word(tokens, index, "RECEIVE") && word(tokens, index + 1, "TOP")
                || cases == 0
                    && [
                        "SELECT",
                        "UPDATE",
                        "DELETE",
                        "INSERT",
                        "EXEC",
                        "EXECUTE",
                        "MERGE",
                        "CREATE",
                        "ALTER",
                        "DECLARE",
                        "RETURN",
                        "BEGIN",
                        "END",
                        "IF",
                        "ELSE",
                        "OPEN",
                        "FETCH",
                        "CLOSE",
                        "DEALLOCATE",
                        "GRANT",
                        "DENY",
                        "REVOKE",
                        "RESTORE",
                        "DROP",
                    ]
                    .iter()
                    .any(|keyword| word(tokens, index, keyword))
            {
                break;
            }
            // IS DISTINCT FROM compares two values.
            let from = word(tokens, index, "FROM") && !word(tokens, index - 1, "DISTINCT");
            if cases == 0 && from {
                in_from = true;
            } else if cases == 0
                && [
                    "WHERE",
                    "GROUP",
                    "HAVING",
                    "ORDER",
                    "FOR",
                    "OPTION",
                    "UNION",
                    "EXCEPT",
                    "INTERSECT",
                ]
                .iter()
                .any(|key| word(tokens, index, key))
            {
                in_from = false;
            }
            if cases == 0
                && (from
                    || word(tokens, index, "JOIN")
                    || in_from && punctuation(tokens, index, ','))
                && let Some((table, end)) = table_name(tokens, index + 1)
                && !punctuation(tokens, end, '(')
            {
                let alias = if word(tokens, end, "AS") {
                    name_part_at(tokens, end + 1)
                } else if [
                    "WHERE",
                    "JOIN",
                    "INNER",
                    "LEFT",
                    "RIGHT",
                    "FULL",
                    "CROSS",
                    "ON",
                    "WITH",
                    "GROUP",
                    "ORDER",
                    "HAVING",
                    "OPTION",
                    "UNION",
                    "EXCEPT",
                    "INTERSECT",
                    "END",
                    "FOR",
                    "SELECT",
                    "INSERT",
                    "DELETE",
                    "UPDATE",
                    "SET",
                    "RETURN",
                    "GO",
                ]
                .iter()
                .any(|keyword| word(tokens, end, keyword))
                {
                    None
                } else {
                    name_part_at(tokens, end)
                };
                sources.push(Source {
                    table,
                    alias: alias.map(str::to_owned),
                    line: token.line,
                });
            }
        }
    }
    sources
}

fn table_accesses(tokens: &[Token], start: usize, accesses: &mut Vec<Access>) {
    let operation = if word(tokens, start, "SELECT") {
        Operation::Select
    } else if word(tokens, start, "INSERT") {
        Operation::Insert
    } else if word(tokens, start, "UPDATE") {
        Operation::Update
    } else if word(tokens, start, "DELETE") {
        Operation::Delete
    } else {
        return;
    };
    let mut first = start + 1;
    let mut target_source = None;
    let mut sources = if operation == Operation::Select {
        table_sources(tokens, first)
    } else {
        let optional = match operation {
            Operation::Insert => "INTO",
            Operation::Delete => "FROM",
            _ => "",
        };
        first += usize::from(word(tokens, first, optional));
        let Some((mut table, end)) = table_name(tokens, first) else {
            return;
        };
        let mut sources = Vec::new();
        if operation != Operation::Insert {
            sources = table_sources(tokens, end);
            let alias_match = sources.iter().position(|source| {
                source
                    .alias
                    .as_ref()
                    .is_some_and(|alias| alias.eq_ignore_ascii_case(&table))
            });
            target_source = alias_match.or_else(|| {
                sources.iter().position(|source| {
                    source.table.eq_ignore_ascii_case(&table)
                        || (!table.contains('.')
                            && source
                                .table
                                .rsplit('.')
                                .next()
                                .is_some_and(|name| name.eq_ignore_ascii_case(&table)))
                })
            });
            if let Some(index) = target_source {
                table.clone_from(&sources[index].table);
            }
        }
        accesses.push(Access {
            table,
            line: tokens[start].line,
            operation,
        });
        sources
    };
    if let Some(index) = target_source {
        sources.remove(index);
    }
    accesses.extend(sources.into_iter().map(read));
}

fn read(source: Source) -> Access {
    Access {
        table: source.table,
        line: source.line,
        operation: Operation::Select,
    }
}

// Common table expression names, each with the tokens of the statement that
// can use it.
fn common_tables(tokens: &[Token]) -> Vec<(Range<usize>, &str)> {
    let mut found = Vec::new();
    for start in 0..tokens.len() {
        if !word(tokens, start, "WITH") {
            continue;
        }
        let mut next = start + 1;
        let mut names = Vec::new();
        while let Some(name) = name_part_at(tokens, next) {
            let mut i = next + 1;
            if punctuation(tokens, i, '(') {
                i = dynamic::after_parens(tokens, i);
            }
            if !word(tokens, i, "AS") || !punctuation(tokens, i + 1, '(') {
                break;
            }
            names.push(name);
            i = dynamic::after_parens(tokens, i + 1);
            if !punctuation(tokens, i, ',') {
                break;
            }
            next = i + 1;
        }
        if !names.is_empty() {
            let end = dynamic::statement_end(tokens, start, 0);
            found.extend(names.into_iter().map(|name| (start..end, name)));
        }
    }
    found
}

// A MERGE action names no target of its own, and a rowset function is not a
// table. Both write something this reader cannot follow. Also returns where to
// look for what a statement with a rowset target reads.
fn unread_write(tokens: &[Token], start: usize) -> Option<(Operation, Option<usize>)> {
    let (operation, optional) = if word(tokens, start, "INSERT") {
        (Operation::Insert, "INTO")
    } else if word(tokens, start, "UPDATE") {
        (Operation::Update, "")
    } else if word(tokens, start, "DELETE") {
        (Operation::Delete, "FROM")
    } else {
        return None;
    };
    let target = start + 1 + usize::from(word(tokens, start + 1, optional));
    let action = start > 0 && word(tokens, start - 1, "THEN");
    let rowset = ["OPENDATASOURCE", "OPENQUERY", "OPENROWSET"]
        .iter()
        .any(|function| word(tokens, target, function));
    // INSERT reads through a SELECT, which is a statement of its own here.
    let sources = (rowset && operation != Operation::Insert).then_some(target + 1);
    (action || rowset).then_some((operation, sources))
}

// A common table expression is not a table, and its body records what it reads.
// Returns a write this reader cannot follow to a table.
fn physical_accesses(
    tokens: &[Token],
    start: usize,
    common: &[(Range<usize>, &str)],
    accesses: &mut Vec<Access>,
) -> Option<Access> {
    // These write verbs start no statement. FOR UPDATE belongs to a cursor or a
    // trigger. ON DELETE NO ACTION belongs to a foreign key, and since SET
    // NOCOUNT ON can precede a statement, the action is read too. The other
    // foreign key actions start with reserved words, which name no table.
    if start > 0
        && !word(tokens, start, "SELECT")
        && (word(tokens, start - 1, "FOR")
            || word(tokens, start - 1, "ON")
                && word(tokens, start + 1, "NO")
                && word(tokens, start + 2, "ACTION"))
    {
        return None;
    }
    let mut index = accesses.len();
    let mut unread = None;
    if let Some((operation, sources)) = unread_write(tokens, start) {
        unread = Some(Access {
            table: String::new(),
            line: tokens[start].line,
            operation,
        });
        if let Some(from) = sources {
            accesses.extend(table_sources(tokens, from).into_iter().map(read));
        }
    } else {
        table_accesses(tokens, start, accesses);
    }
    while index < accesses.len() {
        let table = &accesses[index].table;
        if common
            .iter()
            .any(|(range, name)| range.contains(&start) && name.eq_ignore_ascii_case(table))
        {
            let access = accesses.remove(index);
            if access.operation != Operation::Select {
                unread = Some(access);
            }
        } else {
            index += 1;
        }
    }
    unread
}

fn header_comments(source: &str, spans: &mut [Span], start: usize, end: usize) {
    let inside = spans.partition_point(|span| span.start < start);
    let mut boundary = start;
    for span in spans[..inside].iter_mut().rev() {
        let gap = &source[span.end..boundary];
        let preceding_line = source[..span.start].rsplit('\n').next().unwrap_or_default();
        if !gap.trim().is_empty()
            || gap.bytes().filter(|&byte| byte == b'\n').count() > 1
            || !preceding_line.trim().is_empty()
        {
            break;
        }
        span.kind = SearchKind::Header;
        boundary = span.start;
    }
    for span in spans[inside..]
        .iter_mut()
        .take_while(|span| span.start < end)
    {
        span.kind = SearchKind::Header;
    }
}

#[cfg(test)]
pub(crate) fn extract(source: &str) -> SqlFacts {
    extract_with_spans(source).0
}

pub(crate) fn extract_with_spans(source: &str) -> (SqlFacts, Vec<Span>) {
    let mut spans = Vec::new();
    let tokens = tokenize(source, Some(&mut spans));
    let mut facts = SqlFacts::default();
    let mut procedure = None::<usize>;
    let common = common_tables(&tokens);
    let mut i = 0;
    while i < tokens.len() {
        let start = i;
        i += 1;
        if batch_separator(&tokens, start) {
            procedure = None;
            continue;
        }
        if let Some(end) = after_permissions(&tokens, start) {
            i = end;
            continue;
        }

        let create = word(&tokens, start, "CREATE");
        let alter = word(&tokens, start, "ALTER");
        let line = tokens[start].line;
        if create || alter {
            let kind = if create && word(&tokens, i, "OR") && word(&tokens, i + 1, "ALTER") {
                i + 2
            } else {
                i
            };
            if word(&tokens, kind, "PROC") || word(&tokens, kind, "PROCEDURE") {
                procedure = None;
                if let Some((name, end)) = object_name(&tokens, kind + 1) {
                    procedure = Some(facts.procedures.len());
                    let until = (end..tokens.len())
                        .find(|&pos| batch_separator(&tokens, pos))
                        .unwrap_or(tokens.len());
                    let body = (end..until)
                        .find(|&pos| {
                            word(&tokens, pos, "AS")
                                && !word(&tokens, pos - 1, "EXECUTE")
                                && !matches!(&tokens[pos - 1].kind, Kind::Word(name) if name.starts_with('@'))
                        })
                        .unwrap_or(end);
                    let header_end = tokens.get(body).map_or(source.len(), |token| token.offset);
                    header_comments(source, &mut spans, tokens[start].offset, header_end);
                    facts.procedures.push(Procedure {
                        name,
                        line,
                        accesses: Vec::new(),
                        executions: dynamic::extract(&tokens[end..until]),
                        gaps: Vec::new(),
                    });
                    i = end;
                }
            } else if create
                && word(&tokens, kind, "TABLE")
                && let Some((name, end)) = object_name(&tokens, kind + 1)
            {
                // Brackets let a temporary name through the word check.
                if tables::scope(&name) != tables::Scope::Temporary {
                    facts.tables.push((name, line));
                }
                i = end;
            } else if word(&tokens, kind, "VIEW")
                && let Some((name, end)) = object_name(&tokens, kind + 1)
            {
                procedure = None;
                facts.views.push((name, line));
                i = end;
            }
        } else if let Some(index) = procedure {
            let proc = &mut facts.procedures[index];
            // Several MERGE actions on one line are one unread step.
            if let Some(write) = physical_accesses(&tokens, start, &common, &mut proc.accesses)
                && proc.gaps.last().is_none_or(|gap| gap.line != write.line)
            {
                proc.gaps.push(Gap {
                    line: write.line,
                    reason: "Cannot resolve the write target to a single table".into(),
                });
            }
        }
    }
    (facts, spans)
}

#[cfg(test)]
mod tests {
    use super::{Operation, Procedure, SearchKind, extract, extract_with_spans};

    #[test]
    fn records_procedure_headers_and_body_comments_with_original_offsets() {
        let source = concat!(
            "GO -- 배치 메모\r\n",
            "-- 주문 변경\r\n",
            "CREATE OR ALTER PROC dbo.ChangeOrder @id AS int /* 키 설명 */\r\n",
            "WITH EXECUTE AS OWNER /* 실행 권한 */ AS\r\n",
            "/* 본문 메모 /* 내부 */ 끝 */\r\n",
            "SELECT N'-- 거짓 주석 '' /* 문자열 */ ', [/* 열 이름 */];\r\n",
            "GO\r\n",
        );
        let (facts, spans) = extract_with_spans(source);
        assert_eq!(facts.procedures[0].name, "dbo.ChangeOrder");
        let matches: Vec<_> = spans
            .iter()
            .map(|span| (span.kind, span.line, &source[span.start..span.end]))
            .collect();
        assert_eq!(
            matches,
            [
                (SearchKind::Comment, 1, "-- 배치 메모"),
                (SearchKind::Header, 2, "-- 주문 변경"),
                (SearchKind::Header, 3, "/* 키 설명 */"),
                (SearchKind::Header, 4, "/* 실행 권한 */"),
                (SearchKind::Comment, 5, "/* 본문 메모 /* 내부 */ 끝 */"),
            ],
        );
    }

    fn accesses(procedure: &Procedure) -> Vec<(&str, usize, Operation)> {
        procedure
            .accesses
            .iter()
            .map(|access| (access.table.as_str(), access.line, access.operation))
            .collect()
    }

    #[test]
    fn extracts_literal_inserts_and_ignores_decoys() {
        let sql = concat!(
            "CREATE TABLE [sales].[Orders] (id int);\r\n",
            "GO\r\n",
            "create or alter procedure [sales].[SaveOrder] AS\r\n",
            "-- INSERT INTO sales.CommentDecoy VALUES (1);\r\n",
            "/* /* nested */ INSERT INTO sales.BlockDecoy VALUES (1); */\r\n",
            "EXEC(N'INSERT INTO sales.StringDecoy VALUES (''x'')');\r\n",
            "INSERT INTO @local VALUES (1);\r\n",
            "insert into [sales].[Orders] VALUES (1);\r\n",
            "GO 2 -- next batch\r\n",
            "INSERT INTO sales.OutsideProcedure VALUES (1);\r\n",
            "ALTER PROC sales.OtherOrder AS INSERT [sales].[Order]]Items] VALUES (1);",
        );
        let facts = extract(sql);
        assert_eq!(facts.tables, vec![("sales.Orders".into(), 1)]);
        assert_eq!(facts.procedures.len(), 2);
        assert_eq!(facts.procedures[0].name, "sales.SaveOrder");
        assert_eq!(facts.procedures[0].line, 3);
        assert_eq!(
            accesses(&facts.procedures[0]),
            vec![("sales.Orders", 8, Operation::Insert)]
        );
        assert_eq!(facts.procedures[1].name, "sales.OtherOrder");
        assert_eq!(facts.procedures[1].line, 11);
        assert_eq!(
            accesses(&facts.procedures[1]),
            vec![("sales.Order]Items", 11, Operation::Insert)]
        );
    }

    #[test]
    fn separates_join_reads_from_update_and_delete_targets() {
        let facts = extract(concat!(
            "CREATE PROC sales.ChangeOrder AS\n",
            "SELECT o.id FROM sales.Orders AS o\n",
            "    JOIN [sales].[Customers] c ON o.customer_id = c.id;\n",
            "UPDATE o SET count = CASE WHEN count = 1 THEN 2 ELSE count END FROM sales.Orders o\n",
            "    JOIN sales.Customers AS c ON o.customer_id = c.id;\n",
            "DELETE FROM o FROM sales.Orders AS o\n",
            "    JOIN sales.ExpiredOrders e ON e.id = o.id;\n",
            "DELETE FROM sales.ArchivedOrders;\n",
            "INSERT sales.OrderHistory SELECT id FROM sales.Orders;\n",
            "EXEC(N'SELECT * FROM sales.DynamicOnly');\n",
        ));
        assert_eq!(
            accesses(&facts.procedures[0]),
            vec![
                ("sales.Orders", 2, Operation::Select),
                ("sales.Customers", 3, Operation::Select),
                ("sales.Orders", 4, Operation::Update),
                ("sales.Customers", 5, Operation::Select),
                ("sales.Orders", 6, Operation::Delete),
                ("sales.ExpiredOrders", 7, Operation::Select),
                ("sales.ArchivedOrders", 8, Operation::Delete),
                ("sales.OrderHistory", 9, Operation::Insert),
                ("sales.Orders", 9, Operation::Select),
            ]
        );
    }
}
