//! Names that statements use as tables, and which of them no file defines.
use std::collections::{BTreeMap, HashSet};

use super::short_name;

// SQL Server keeps these older catalog views usable without the sys schema.
const CATALOG: &[&str] = &[
    "sysaltfiles",
    "syscacheobjects",
    "syscharsets",
    "syscolumns",
    "syscomments",
    "sysconfigures",
    "sysconstraints",
    "syscurconfigs",
    "sysdatabases",
    "sysdepends",
    "sysdevices",
    "sysfilegroups",
    "sysfiles",
    "sysforeignkeys",
    "sysfulltextcatalogs",
    "sysindexes",
    "sysindexkeys",
    "syslanguages",
    "syslockinfo",
    "syslocks",
    "syslogins",
    "sysmembers",
    "sysmessages",
    "sysobjects",
    "sysoledbusers",
    "sysopentapes",
    "sysperfinfo",
    "syspermissions",
    "sysprocesses",
    "sysprotects",
    "sysreferences",
    "sysremotelogins",
    "sysservers",
    "systypes",
    "sysusers",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    Local,
    System,
    // Another database or server.
    Foreign,
    Temporary,
}

pub(crate) fn scope(name: &str) -> Scope {
    let short = short_name(name);
    if short.trim_start_matches('[').starts_with(['#', '@']) {
        return Scope::Temporary;
    }
    let mut qualifiers = Vec::new();
    let mut rest = &name[..name.len() - short.len()];
    while let Some(prefix) = rest.strip_suffix('.') {
        let last = short_name(prefix);
        qualifiers.push(last);
        rest = &prefix[..prefix.len() - last.len()];
    }
    let is = |value: &str, expected: &str| value.eq_ignore_ascii_case(expected);
    let schema = qualifiers.first().copied().unwrap_or("dbo");
    if qualifiers
        .iter()
        .any(|q| is(q, "sys") || is(q, "information_schema"))
        || is(schema, "dbo") && CATALOG.iter().any(|view| is(short, view))
    {
        Scope::System
    } else if qualifiers.len() > 1 {
        Scope::Foreign
    } else {
        Scope::Local
    }
}

// The name without `dbo`, the schema a definition written without one most
// likely belongs to.
pub(crate) fn without_dbo(name: &str) -> Option<&str> {
    let short = short_name(name);
    name.strip_suffix(short)?
        .eq_ignore_ascii_case("dbo.")
        .then_some(short)
}

/// The tables that `references` name and no definition answers to, by folded
/// name, each with the spelling that sorts first. The result depends only on
/// the two sets, never on the order in which files are read. `defined` holds
/// the folded names of tables and views.
pub(crate) fn undefined<'a>(
    defined: &HashSet<String>,
    references: impl IntoIterator<Item = &'a str>,
) -> BTreeMap<String, &'a str> {
    let defined_short: HashSet<&str> = defined.iter().map(|name| short_name(name)).collect();
    let mut found = BTreeMap::<String, &str>::new();
    for name in references {
        if scope(name) != Scope::Local {
            continue;
        }
        let key = name.to_ascii_lowercase();
        let known = defined.contains(&key)
            || short_name(&key) == key && defined_short.contains(key.as_str())
            || without_dbo(&key).is_some_and(|short| defined.contains(short));
        if !known {
            let spelling = found.entry(key).or_insert(name);
            *spelling = (*spelling).min(name);
        }
    }
    // A name without a schema stands alone only while no schema is written for it.
    let qualified: HashSet<String> = found
        .keys()
        .filter(|key| short_name(key) != *key)
        .map(|key| short_name(key).to_owned())
        .collect();
    found.retain(|key, _| !qualified.contains(key));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_names_that_are_not_tables_of_this_database() {
        for (name, expected) in [
            ("Orders", Scope::Local),
            ("sales.Orders", Scope::Local),
            ("dbo.[Order.History]", Scope::Local),
            ("#work", Scope::Temporary),
            ("[#a.b]", Scope::Temporary),
            ("sys.objects", Scope::System),
            ("master.sys.databases", Scope::System),
            ("Information_Schema.Columns", Scope::System),
            ("sysobjects", Scope::System),
            ("dbo.SysColumns", Scope::System),
            ("sales.sysobjects", Scope::Local),
            ("Other.dbo.Orders", Scope::Foreign),
            ("Other..Orders", Scope::Foreign),
            ("Box.Other.dbo.Orders", Scope::Foreign),
        ] {
            assert_eq!(scope(name), expected, "{name}");
        }
    }
}
