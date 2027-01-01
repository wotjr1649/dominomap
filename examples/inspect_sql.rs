//! Print a syntax tree and checker diagnostics without executing SQL.
use anyhow::Result;
use std::io::{self, Read};

fn main() -> Result<()> {
    let mut sql = String::new();
    io::stdin().read_to_string(&mut sql)?;
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_mssql::LANGUAGE.into())?;
    let tree = parser
        .parse(&sql, None)
        .ok_or_else(|| anyhow::anyhow!("Missing SQL tree"))?;
    println!("{}", tree.root_node().to_sexp());
    let report = tree_check::inspect(&tree, sql.as_bytes());
    println!("{}", tree_check::json_line("stdin", &report));
    if !report.ok() {
        std::process::exit(1)
    }
    Ok(())
}
