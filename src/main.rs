mod csharp;
mod graph;
mod index;
mod project;
mod scope;
mod search;
mod sql;
mod store;

use anyhow::{Context, Result, bail};
use scope::Scope;
use search::{Hit, compact};
use sql::Reader;
use std::collections::{BTreeMap, BTreeSet};
use std::{env, path::PathBuf, process::ExitCode};
use store::{Answer, Direction, Rows, Step};

const USAGE: &str = "Usage: dominomap <trace BUTTON | impact TABLE | find TEXT> [--root DIR] [--db FILE] [--details] [--exclude FILE] [--deployment TSV] [--at FILE:LINE (trace or impact)] [--sql-parser legacy|tree-sitter (default: tree-sitter)]";

fn cell(s: &str) -> String {
    s.replace(['\t', '\r', '\n'], " ")
}

fn print_row(fields: &[&str]) {
    println!(
        "{}",
        fields
            .iter()
            .map(|s| cell(s))
            .collect::<Vec<_>>()
            .join("\t")
    );
}

fn report_paths(steps: &[Step], details: bool) {
    if details {
        println!("from\tto\tconfidence\treason\tfile\tline");
    }
    for s in steps {
        let target = s.to.as_deref().unwrap_or("?");
        if details {
            print_row(&[
                &s.from,
                target,
                &s.confidence,
                &s.reason,
                &s.evidence.file,
                &s.evidence.line.to_string(),
            ]);
        } else {
            println!("{} -> {target} ({})", s.from, s.reason);
        }
    }
}

fn report_matches(hits: &[Hit], details: bool) {
    if details {
        println!("match\tkind\tbasis\tproject\tfile\tline");
        for h in hits {
            print_row(&[
                &h.text,
                h.kind.label(),
                h.basis.label(),
                &h.project,
                &h.file,
                &h.line.to_string(),
            ]);
        }
        return;
    }
    let mut counts = BTreeMap::new();
    for h in hits {
        *counts.entry((h.kind, compact(&h.text))).or_insert(0usize) += 1;
    }
    for h in hits {
        if let Some(count) = counts.remove(&(h.kind, compact(&h.text))) {
            let copies = if count > 1 {
                format!(", {count} locations")
            } else {
                String::new()
            };
            println!(
                "{} ({}, {}{} at {}:{})",
                cell(&h.text),
                h.kind.label(),
                h.basis.label(),
                copies,
                cell(&h.file),
                h.line
            );
        }
    }
}

fn project_name(label: &str) -> Option<&str> {
    let (name, _) = label.strip_prefix('[')?.split_once("] ")?;
    name.to_ascii_lowercase()
        .ends_with(".csproj")
        .then_some(name)
}

fn report(answer: Answer, details: bool, scope: &Scope) {
    let mut projects = BTreeSet::new();
    match &answer.rows {
        Rows::Paths(steps) => {
            let count = |level| steps.iter().filter(|s| s.confidence == level).count();
            let missing = steps
                .iter()
                .filter(|s| {
                    s.to.is_none()
                        && s.reason.split(" | ").any(|part| {
                            part.starts_with("Missing ")
                                && !part.starts_with("Missing or ambiguous")
                                || part.starts_with("No matching definition")
                                || part.starts_with("No matching base definition")
                        })
                })
                .count();
            print!(
                "confirmed {} | inferred {} | unresolved {} | missing definitions {missing}",
                count("confirmed"),
                count("inferred"),
                count("unresolved")
            );
            if answer.undefined > 0 {
                print!(" | tables without definition {}", answer.undefined);
            }
            for step in steps {
                projects.extend(project_name(&step.from));
                projects.extend(step.to.as_deref().and_then(project_name));
            }
        }
        Rows::Matches(hits) => {
            print!("matches {} | locations only", hits.len());
            let unknown = hits.iter().filter(|h| h.project == "unverified").count();
            if unknown > 0 {
                print!(" | project unverified {unknown}");
            }
            projects.extend(
                hits.iter()
                    .map(|h| h.project.as_str())
                    .filter(|name| !name.is_empty() && *name != "unverified"),
            );
        }
    }
    print!(" | excluded {}", answer.excluded.len());
    let mut counts = BTreeMap::new();
    for (_, reason) in &answer.excluded {
        *counts.entry(reason).or_insert(0usize) += 1;
    }
    for (reason, count) in counts {
        print!(" ({reason} {count})");
    }
    print!(
        " | read failures 0{} | source",
        index::unread_summary(&answer.unread)
    );
    if scope.has_deployment() && !projects.is_empty() {
        for project in projects {
            print!(
                " | deployment [{}] {}",
                cell(project),
                cell(&scope.deployment(project))
            );
        }
    } else {
        print!(" | deployment unverified");
    }
    println!();
    if details && !answer.excluded.is_empty() {
        eprintln!(
            "{}",
            index::exclusion_details(&answer.excluded).trim_start()
        );
    }
    if details && !answer.unread.is_empty() {
        eprintln!("{}", index::unread_details(&answer.unread).trim_start());
    }
    match &answer.rows {
        Rows::Paths(rows) => report_paths(rows, details),
        Rows::Matches(hits) => report_matches(hits, details),
    }
}

fn run() -> Result<()> {
    let mut args = env::args().skip(1);
    let direction = match args.next().as_deref() {
        Some("trace") => Direction::Trace,
        Some("impact") => Direction::Impact,
        Some("find") => Direction::Find,
        Some("--help" | "-h") => {
            println!("{USAGE}");
            return Ok(());
        }
        _ => bail!(USAGE),
    };
    let term = args
        .next()
        .filter(|s| !s.trim().is_empty() && !s.starts_with("--"))
        .context(USAGE)?;
    let mut root = PathBuf::from(".");
    let mut db = PathBuf::from("dominomap.sqlite3");
    let mut details = false;
    let mut exclude = None;
    let mut deployment = None;
    let mut at = None;
    let mut sql_reader = Reader::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--root" | "--db" | "--exclude" | "--deployment" | "--at" | "--sql-parser" => {
                let value = args
                    .next()
                    .filter(|v| !v.is_empty() && !v.starts_with("--"))
                    .context(USAGE)?;
                match arg.as_str() {
                    "--root" => root = value.into(),
                    "--db" => db = value.into(),
                    "--exclude" => exclude = Some(PathBuf::from(value)),
                    "--sql-parser" => {
                        sql_reader = match value.as_str() {
                            "legacy" => Reader::Legacy,
                            "tree-sitter" => Reader::TreeSitter,
                            _ => bail!("--sql-parser expects legacy or tree-sitter"),
                        };
                    }
                    "--at" => {
                        if direction == Direction::Find {
                            bail!("--at applies only to trace and impact");
                        }
                        at = Some(scope::location(&value)?);
                    }
                    _ => deployment = Some(PathBuf::from(value)),
                }
            }
            "--details" => details = true,
            _ => bail!("Unknown option {arg}\n{USAGE}"),
        }
    }
    let scope = Scope::load(exclude.as_deref(), deployment.as_deref())?;
    let answer = store::query(
        &db,
        &root,
        direction,
        &term,
        &scope,
        at.as_ref(),
        sql_reader,
    )?;
    report(answer, details, &scope);
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("dominomap: {error:#}");
            ExitCode::FAILURE
        }
    }
}
