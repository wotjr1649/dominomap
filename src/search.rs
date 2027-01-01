//! Search annotated source ranges without persisting comment contents or queries.
use anyhow::{Context, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::project::Projects;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Label,
    Name,
    Table,
    View,
    UndefinedTable,
    Procedure,
    Header,
    Comment,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Label => "label",
            Self::Name => "name",
            Self::Table => "table",
            Self::View => "view, content not analyzed",
            Self::UndefinedTable => "table without definition",
            Self::Procedure => "procedure",
            Self::Header => "procedure header",
            Self::Comment => "comment",
        }
    }

    fn documentation(self) -> bool {
        matches!(self, Self::Header | Self::Comment)
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Span {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
    pub line: usize,
}

impl Span {
    pub fn new(kind: Kind, start: usize, end: usize, line: usize) -> Self {
        Self {
            kind,
            start,
            end,
            line,
        }
    }
}

pub(crate) fn compact(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Hit {
    // Declaration order is the stable sort order of the report.
    pub basis: Basis,
    pub kind: Kind,
    pub text: String,
    pub file: String,
    pub line: usize,
    pub project: String,
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Basis {
    Exact,
    Partial,
    TextOnly,
}

impl Basis {
    pub fn label(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Partial => "partial",
            Self::TextOnly => "text only",
        }
    }
}

pub(crate) struct Search {
    term: String,
    hits: Vec<Hit>,
}

impl Search {
    pub fn new(term: &str) -> Self {
        Self {
            term: compact(term),
            hits: vec![],
        }
    }

    pub fn file(&mut self, file: &str, source: &str, spans: &[Span]) -> Result<()> {
        for span in spans {
            let value = source
                .get(span.start..span.end)
                .context("Invalid cached search span")?;
            self.record(span.kind, value, file, span.line);
        }
        Ok(())
    }

    fn record(&mut self, kind: Kind, value: &str, file: &str, line: usize) {
        let key = compact(value);
        let Some(first) = key.find(&self.term) else {
            return;
        };
        let mut push = |text: &str, basis, line| {
            self.hits.push(Hit {
                basis,
                kind,
                text: text.into(),
                file: file.into(),
                line,
                project: String::new(),
            })
        };
        if !kind.documentation() {
            let short = matches!(
                kind,
                Kind::Procedure | Kind::Table | Kind::View | Kind::UndefinedTable
            ) && crate::sql::short_name(&key) == self.term;
            let basis = if key == self.term || short {
                Basis::Exact
            } else {
                Basis::Partial
            };
            push(value, basis, line);
            return;
        }

        // Map byte offsets in the compact string back to the original spelling.
        // Only the matched words leave this function, even in detailed reports.
        let mut offsets = Vec::new();
        let mut row = line;
        for (pos, c) in value.char_indices() {
            if c == '\n' {
                row += 1;
            }
            if !c.is_whitespace() {
                offsets.extend((pos..pos + c.len_utf8()).map(|i| (i, row)));
            }
        }
        for (offset, _) in key[first..].match_indices(&self.term) {
            let index = first + offset;
            let (start, row) = offsets[index];
            let end = offsets[index + self.term.len() - 1].0 + 1;
            push(&value[start..end], Basis::TextOnly, row);
        }
    }

    pub fn finish(mut self, db: &Connection, projects: &Projects) -> Result<Vec<Hit>> {
        // A SQL definition and its spelling come from the same index used by impact.
        let mut query = db.prepare(
            "SELECT kind,name,file,line,id FROM nodes
             WHERE kind IN ('table','view','undefined','procedure')",
        )?;
        // A table without a definition is located where SQL first names it.
        let mut first =
            db.prepare("SELECT file,line FROM edges WHERE to_id=? ORDER BY file,line LIMIT 1")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let name = row.get_ref(1)?.as_str()?;
            let kind = match row.get_ref(0)?.as_str()? {
                "table" => Kind::Table,
                "view" => Kind::View,
                "undefined" => Kind::UndefinedTable,
                _ => Kind::Procedure,
            };
            if kind != Kind::UndefinedTable {
                self.record(kind, name, row.get_ref(2)?.as_str()?, row.get(3)?);
            } else if compact(name).contains(&self.term) {
                let (file, line) = first.query_row([row.get::<_, usize>(4)?], |r| {
                    Ok((r.get::<_, String>(0)?, r.get(1)?))
                })?;
                self.record(kind, name, &file, line);
            }
        }
        let mut hits = Vec::new();
        for hit in self.hits {
            if hit.file.to_ascii_lowercase().ends_with(".cs") {
                let owners = projects.owners(&hit.file);
                if owners.is_empty() {
                    hits.push(Hit {
                        project: "unverified".into(),
                        ..hit
                    });
                    continue;
                }
                for project in owners {
                    hits.push(Hit {
                        project,
                        ..hit.clone()
                    });
                }
            } else {
                hits.push(hit);
            }
        }
        hits.sort_unstable();
        hits.dedup();
        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_only_the_original_match_and_its_first_line() {
        let mut search = Search::new(" 배송보류 ");
        search.record(
            Kind::Header,
            "/* 설명\n   배송   보류 항목\n배송보류 */",
            "test.sql",
            12,
        );
        assert_eq!(search.hits.len(), 2);
        assert_eq!(
            (&*search.hits[0].text, search.hits[0].line),
            ("배송   보류", 13)
        );
        assert_eq!(
            (&*search.hits[1].text, search.hits[1].line),
            ("배송보류", 14)
        );
    }
}
